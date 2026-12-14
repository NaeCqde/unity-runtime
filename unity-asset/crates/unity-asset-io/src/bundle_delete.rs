//! Deleting objects from a bundle.
//!
//! A deleted object's body is dropped and its row leaves the object table, so every reference to
//! it has to go first: [`Bundle::delete_objects`] walks every parsed object, rewrites the `PPtr`
//! fields that point at a deleted object, and only then removes the rows. Resources (`.resS`)
//! are left as they are — their bytes are shared by offsets, and trimming them is a separate job.
//!
//! Both halves have a hook, for callers that need to see the tree while they decide:
//!
//! - [`Bundle::delete_matching`] asks per object, with its file, path id, class and `m_Name`.
//! - [`Bundle::rewrite_references`] asks per `PPtr`, with the object that holds it and the field
//!   path down to it, and takes the value to write back.

use crate::bundle::Bundle;
use crate::value::Val;
use anyhow::Result;

/// One object to delete: the file index (into [`Bundle::files`]) and the path id.
pub type Target = (usize, i64);

/// What a reference to a deleted object becomes.
///
/// The default, `m_FileID = 0` and `m_PathID = 0`, is what Unity writes for "no object".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Replacement {
    pub file_id: i64,
    pub path_id: i64,
}

/// An object as the walk sees it: where it lives, what its class is called, and its `m_Name`.
#[derive(Clone, Debug)]
pub struct Object {
    pub file: usize,
    pub path_id: i64,
    /// The class name (the type tree's own name, else the built-in name of the class id).
    pub class: Option<String>,
    /// The object's `m_Name`, when it has one.
    pub name: Option<String>,
}

/// A `PPtr` that names a deleted object: the object that holds it and the field path down to it.
#[derive(Clone, Debug)]
pub struct Reference<'a> {
    /// The object the reference sits in.
    pub holder: Object,
    /// Field names from the object's root to the `PPtr` (`m_GameObject`, `m_Materials[0]`, ...).
    pub path: &'a [String],
}

impl Bundle {
    /// Delete objects and point every reference to them at [`Replacement::default`].
    ///
    /// Returns the number of objects that went. A `PPtr` that names a deleted object becomes the
    /// null reference (`m_FileID = 0`, `m_PathID = 0`), which is what Unity writes for "no
    /// object". Objects that were not deleted keep their bytes: the reference fix-ups rewrite only
    /// the objects that held one.
    pub fn delete_objects(&mut self, targets: &[Target]) -> Result<usize> {
        self.delete_objects_with(targets, None)
    }

    /// The same, with the value to write instead of each reference (`None` keeps the default).
    pub fn delete_objects_with(
        &mut self,
        targets: &[Target],
        replacement: Option<Replacement>,
    ) -> Result<usize> {
        if targets.is_empty() {
            return Ok(0);
        }
        self.rewrite_references(targets, replacement, |_| true)?;
        Ok(remove_rows(self, targets))
    }

    /// Delete every object the callback says yes to.
    ///
    /// The callback runs before anything is written and sees each object's file, path id, class
    /// name and `m_Name` — enough to name a decoy by its class and by its name. References to the
    /// chosen objects are then pointed at `replacement`.
    pub fn delete_matching<F>(
        &mut self,
        replacement: Option<Replacement>,
        mut decide: F,
    ) -> Result<usize>
    where
        F: FnMut(&Object) -> bool,
    {
        let mut targets = Vec::new();
        for file in 0..self.files().len() {
            let Some(serialized) = self.files().get(file) else {
                continue;
            };
            for object in serialized.objects() {
                let Ok(value) = serialized.read_object(object) else {
                    continue;
                };
                let class = serialized
                    .type_of(object)
                    .map(|kind| serialized.class_name(kind.class_id));
                let info = Object {
                    file,
                    path_id: object.path_id,
                    class,
                    name: name_of(&value),
                };
                if decide(&info) {
                    targets.push((file, object.path_id));
                }
            }
        }
        if targets.is_empty() {
            return Ok(0);
        }
        self.rewrite_references(&targets, replacement, |_| true)?;
        Ok(remove_rows(self, &targets))
    }

    /// Rewrite the `PPtr`s that name one of `targets`, asking before each write.
    ///
    /// The callback sees the holding object and the field path of every reference that names a
    /// deleted object and says whether to write it; a `false` leaves the reference as it was.
    /// Returns how many references were rewritten. Objects whose references did not change are
    /// not written back.
    pub fn rewrite_references<F>(
        &mut self,
        targets: &[Target],
        replacement: Option<Replacement>,
        mut decides: F,
    ) -> Result<usize>
    where
        F: FnMut(&Reference<'_>) -> bool,
    {
        if targets.is_empty() {
            return Ok(0);
        }
        let replacement = replacement.unwrap_or_default();
        let files = self.files().len();
        // `m_FileID` is not a bundle file index: 0 means "the file this object lives in" and
        // `n > 0` names `externals[n - 1]` of that file. Resolve every file's external list
        // once, before any object is rewritten.
        let externals: Vec<Vec<Option<usize>>> =
            (0..files).map(|file| external_files(self, file)).collect();
        let mut writes = Vec::new();
        let mut written = 0;
        for (file, externals) in externals.iter().enumerate() {
            let Some(serialized) = self.files().get(file) else {
                continue;
            };
            for object in serialized.objects() {
                let path_id = object.path_id;
                let Ok(read) = serialized.read_object(object) else {
                    // An object the type tree cannot read cannot hold a reference we can see.
                    continue;
                };
                let holder = Object {
                    file,
                    path_id,
                    class: serialized
                        .type_of(object)
                        .map(|kind| serialized.class_name(kind.class_id)),
                    name: name_of(&read),
                };
                let mut read = read;
                let mut path = Vec::new();
                let changed = rewrite(
                    &mut read,
                    file,
                    externals,
                    targets,
                    replacement,
                    &holder,
                    &mut path,
                    &mut decides,
                    &mut written,
                );
                if changed {
                    writes.push((file, path_id, read));
                }
            }
        }
        for (file, path_id, value) in writes {
            let Some(serialized) = self.file_mut(file) else {
                continue;
            };
            let Some(mut object) = serialized.object_mut(path_id) else {
                continue;
            };
            object.set_val(&value)?;
        }
        Ok(written)
    }
}

/// Where `m_FileID` points, per file: the bundle index of each external, when it is in the
/// bundle.
fn external_files(bundle: &Bundle, file: usize) -> Vec<Option<usize>> {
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

/// The `m_Name` of an object, when it is a string.
fn name_of(value: &Val) -> Option<String> {
    match value {
        Val::Obj(fields) => fields
            .iter()
            .find_map(|(key, field)| match (key.as_str(), field) {
                ("m_Name", Val::Str(name)) => Some(name.clone()),
                _ => None,
            }),
        _ => None,
    }
}

/// Rewrite the `PPtr`s inside `value` that name one of `targets`. Returns whether it changed one.
#[allow(clippy::too_many_arguments)]
fn rewrite<F>(
    value: &mut Val,
    from_file: usize,
    externals: &[Option<usize>],
    targets: &[Target],
    replacement: Replacement,
    holder: &Object,
    path: &mut Vec<String>,
    decides: &mut F,
    written: &mut usize,
) -> bool
where
    F: FnMut(&Reference<'_>) -> bool,
{
    match value {
        Val::Obj(fields) => {
            let is_target = reference_of(fields)
                .and_then(|(file_id, path_id)| {
                    resolve_reference(from_file, externals, file_id, path_id)
                })
                .is_some_and(|r| targets.contains(&r));
            if is_target {
                let asked = Reference {
                    holder: holder.clone(),
                    path,
                };
                if !decides(&asked) {
                    return false;
                }
                for (name, field) in fields.iter_mut() {
                    match name.as_str() {
                        "m_FileID" => *field = Val::Int(replacement.file_id),
                        "m_PathID" => *field = Val::Int(replacement.path_id),
                        _ => {}
                    }
                }
                *written += 1;
                return true;
            }
            let mut changed = false;
            for (name, field) in fields.iter_mut() {
                path.push(name.clone());
                changed |= rewrite(
                    field,
                    from_file,
                    externals,
                    targets,
                    replacement,
                    holder,
                    path,
                    decides,
                    written,
                );
                path.pop();
            }
            changed
        }
        Val::Arr(items) => {
            let mut changed = false;
            for (index, item) in items.iter_mut().enumerate() {
                path.push(format!("[{index}]"));
                changed |= rewrite(
                    item,
                    from_file,
                    externals,
                    targets,
                    replacement,
                    holder,
                    path,
                    decides,
                    written,
                );
                path.pop();
            }
            changed
        }
        _ => false,
    }
}

/// The raw `(m_FileID, m_PathID)` of a `PPtr`, when `fields` is one.
fn reference_of(fields: &[(String, Val)]) -> Option<(i64, i64)> {
    let mut file = None;
    let mut path_id = None;
    for (name, value) in fields {
        match name.as_str() {
            "m_FileID" => file = as_int(value),
            "m_PathID" => path_id = as_int(value),
            _ => {}
        }
    }
    Some((file?, path_id?))
}

/// Follow a `PPtr` as seen from `from_file` to the bundle object it names.
///
/// `m_FileID == 0` is the object's own file; `n > 0` is `externals[n - 1]`. A pointer into a
/// file that is not in the bundle is not a reference to anything this bundle can delete.
fn resolve_reference(
    from_file: usize,
    externals: &[Option<usize>],
    file_id: i64,
    path_id: i64,
) -> Option<Target> {
    let file = if file_id == 0 {
        from_file
    } else {
        let index = usize::try_from(file_id.checked_sub(1)?).ok()?;
        externals.get(index).copied().flatten()?
    };
    Some((file, path_id))
}

/// The integer a `Val` holds, if it holds one.
fn as_int(value: &Val) -> Option<i64> {
    match value {
        Val::Int(v) => Some(*v),
        Val::UInt(v) => i64::try_from(*v).ok(),
        _ => None,
    }
}

/// Drop the rows of the deleted objects.
fn remove_rows(bundle: &mut Bundle, targets: &[Target]) -> usize {
    let mut removed = 0;
    for (file, _) in targets {
        let path_ids: Vec<i64> = targets
            .iter()
            .filter(|(index, _)| index == file)
            .map(|(_, path_id)| *path_id)
            .collect();
        if let Some(serialized) = bundle.file_mut(*file) {
            removed += serialized.remove(&path_ids);
        }
    }
    removed
}

impl Bundle {
    /// Rewrite `PPtr`s by asking a callback, without naming targets first.
    ///
    /// [`Bundle::rewrite_references`] only touches pointers that name one of a fixed set of
    /// targets. This walks **every** pointer in every object instead: the callback sees the
    /// holding object, the field path and the raw `(m_FileID, m_PathID)`, and returns the ids to
    /// write — or `None` to leave that pointer alone. Returns how many pointers it wrote.
    ///
    /// A pointer is rewritten in place, so an object that has no pointer left untouched keeps its
    /// bytes.
    pub fn map_references<F>(&mut self, mut map: F) -> Result<usize>
    where
        F: FnMut(&Reference<'_>, i64, i64) -> Option<Replacement>,
    {
        let mut written = 0;
        for file in 0..self.files().len() {
            let Some(serialized) = self.files().get(file) else {
                continue;
            };
            let ids: Vec<i64> = serialized
                .objects()
                .iter()
                .map(|entry| entry.path_id)
                .collect();
            for path_id in ids {
                let prepared = {
                    let Some(serialized) = self.files().get(file) else {
                        break;
                    };
                    let Some(entry) = serialized
                        .objects()
                        .iter()
                        .find(|entry| entry.path_id == path_id)
                    else {
                        continue;
                    };
                    let class = serialized
                        .type_of(entry)
                        .map(|kind| serialized.class_name(kind.class_id));
                    match serialized.read_object(entry) {
                        Ok(mut value) => {
                            let holder = Object {
                                file,
                                path_id,
                                class,
                                name: name_of(&value),
                            };
                            let mut path = Vec::new();
                            let mut count = 0usize;
                            if map_pointers(&mut value, &holder, &mut path, &mut map, &mut count) {
                                Some((value, count))
                            } else {
                                None
                            }
                        }
                        Err(_) => None,
                    }
                };
                let Some((value, count)) = prepared else {
                    continue;
                };
                if let Some(mut object) = self
                    .file_mut(file)
                    .and_then(|file| file.object_mut(path_id))
                {
                    object.set_val(&value)?;
                }
                written += count;
            }
        }
        Ok(written)
    }
}

/// Walk `value` asking `map` about each `PPtr`. Returns whether anything changed.
fn map_pointers<F>(
    value: &mut Val,
    holder: &Object,
    path: &mut Vec<String>,
    map: &mut F,
    written: &mut usize,
) -> bool
where
    F: FnMut(&Reference<'_>, i64, i64) -> Option<Replacement>,
{
    match value {
        Val::Obj(fields) => {
            if let Some((file_id, path_id)) = reference_of(fields) {
                let asked = Reference {
                    holder: holder.clone(),
                    path,
                };
                let Some(replacement) = map(&asked, file_id, path_id) else {
                    return false;
                };
                for (name, field) in fields.iter_mut() {
                    match name.as_str() {
                        "m_FileID" => *field = Val::Int(replacement.file_id),
                        "m_PathID" => *field = Val::Int(replacement.path_id),
                        _ => {}
                    }
                }
                *written += 1;
                return true;
            }
            let mut changed = false;
            for (name, field) in fields.iter_mut() {
                path.push(name.clone());
                changed |= map_pointers(field, holder, path, map, written);
                path.pop();
            }
            changed
        }
        Val::Arr(items) => {
            let mut changed = false;
            for (index, item) in items.iter_mut().enumerate() {
                path.push(format!("[{index}]"));
                changed |= map_pointers(item, holder, path, map, written);
                path.pop();
            }
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `PPtr` that names `(file, path_id)`.
    fn pptr(file: i64, path_id: i64) -> Val {
        Val::Obj(vec![
            ("m_FileID".to_string(), Val::Int(file)),
            ("m_PathID".to_string(), Val::Int(path_id)),
        ])
    }

    fn field<'a>(value: &'a Val, name: &'a str) -> Option<&'a Val> {
        match value {
            Val::Obj(fields) => fields.iter().find(|(key, _)| key == name).map(|(_, v)| v),
            _ => None,
        }
    }

    fn holder() -> Object {
        Object {
            file: 1,
            path_id: 3,
            class: Some("GameObject".to_string()),
            name: Some("holder".to_string()),
        }
    }

    /// Walk `value` letting every reference through, and collect the paths the hook saw.
    fn rewrite_all(
        value: &mut Val,
        from_file: usize,
        externals: &[Option<usize>],
        targets: &[Target],
    ) -> (bool, usize, Vec<Vec<String>>) {
        let mut path = Vec::new();
        let mut seen = Vec::new();
        let mut written = 0;
        let mut decide = |reference: &Reference<'_>| {
            seen.push(reference.path.to_vec());
            true
        };
        let changed = rewrite(
            value,
            from_file,
            externals,
            targets,
            Replacement::default(),
            &holder(),
            &mut path,
            &mut decide,
            &mut written,
        );
        (changed, written, seen)
    }

    #[test]
    fn a_reference_to_a_deleted_object_becomes_null() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 42))]);
        let (changed, written, seen) = rewrite_all(&mut value, 1, &[], &[(1, 42)]);

        assert!(changed);
        assert_eq!(written, 1);
        assert_eq!(seen, vec![vec!["m_Script".to_string()]]);
        let reference = field(&value, "m_Script").expect("m_Script");
        assert_eq!(field(reference, "m_FileID"), Some(&Val::Int(0)));
        assert_eq!(field(reference, "m_PathID"), Some(&Val::Int(0)));
    }

    #[test]
    fn the_replacement_is_what_was_asked_for() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 42))]);
        let mut path = Vec::new();
        let mut written = 0;
        let mut decide = |_: &Reference<'_>| true;
        let replacement = Replacement {
            file_id: 0,
            path_id: 9,
        };
        rewrite(
            &mut value,
            1,
            &[],
            &[(1, 42)],
            replacement,
            &holder(),
            &mut path,
            &mut decide,
            &mut written,
        );

        let reference = field(&value, "m_Script").expect("m_Script");
        assert_eq!(field(reference, "m_FileID"), Some(&Val::Int(0)));
        assert_eq!(field(reference, "m_PathID"), Some(&Val::Int(9)));
    }

    #[test]
    fn a_callback_that_says_no_leaves_the_reference_alone() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 42))]);
        let mut path = Vec::new();
        let mut written = 0;
        let mut decide = |_: &Reference<'_>| false;
        let changed = rewrite(
            &mut value,
            1,
            &[],
            &[(1, 42)],
            Replacement::default(),
            &holder(),
            &mut path,
            &mut decide,
            &mut written,
        );

        assert!(!changed);
        assert_eq!(written, 0);
        let reference = field(&value, "m_Script").expect("m_Script");
        assert_eq!(field(reference, "m_PathID"), Some(&Val::Int(42)));
    }

    #[test]
    fn a_reference_to_another_object_is_left_alone() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 7))]);
        let (changed, written, _) = rewrite_all(&mut value, 1, &[], &[(1, 42)]);

        assert!(!changed);
        assert_eq!(written, 0);
        let reference = field(&value, "m_Script").expect("m_Script");
        assert_eq!(field(reference, "m_PathID"), Some(&Val::Int(7)));
    }

    /// `m_FileID = 0` names the file the object is in, not bundle file 0.
    #[test]
    fn an_in_file_reference_is_resolved_from_the_owning_file() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 42))]);

        assert!(!rewrite_all(&mut value, 0, &[Some(1)], &[(1, 42)]).0);
        assert!(rewrite_all(&mut value, 1, &[], &[(1, 42)]).0);
    }

    /// `m_FileID = n` names `externals[n - 1]`; the bundle index that external resolves to is
    /// what the target list contains.
    #[test]
    fn an_external_reference_is_resolved_through_the_externals_list() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(1, 42))]);
        let externals = [Some(2)];

        assert!(!rewrite_all(&mut value, 0, &externals, &[(1, 42)]).0);
        assert!(rewrite_all(&mut value, 0, &externals, &[(2, 42)]).0);
    }

    #[test]
    fn a_reference_into_a_file_outside_the_bundle_is_left_alone() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(2, 42))]);

        assert!(!rewrite_all(&mut value, 0, &[Some(0)], &[(0, 42)]).0);
    }

    /// The same path id in another file is a different object.
    #[test]
    fn the_file_index_is_part_of_the_name() {
        let mut value = Val::Obj(vec![("m_Script".to_string(), pptr(0, 42))]);
        let (changed, _, _) = rewrite_all(&mut value, 0, &[Some(1)], &[(1, 42)]);

        assert!(!changed);
        let reference = field(&value, "m_Script").expect("m_Script");
        assert_eq!(field(reference, "m_PathID"), Some(&Val::Int(42)));
    }

    #[test]
    fn references_inside_arrays_are_found() {
        let mut value = Val::Obj(vec![
            ("m_Name".to_string(), Val::Str("x".to_string())),
            (
                "m_Children".to_string(),
                Val::Arr(vec![pptr(0, 5), pptr(0, 9)]),
            ),
        ]);
        let (changed, written, seen) = rewrite_all(&mut value, 2, &[], &[(2, 9)]);

        assert!(changed);
        assert_eq!(written, 1);
        assert_eq!(
            seen,
            vec![vec!["m_Children".to_string(), "[1]".to_string()]]
        );
        let Val::Arr(items) = field(&value, "m_Children").expect("m_Children") else {
            panic!("m_Children is not an array");
        };
        assert_eq!(field(&items[0], "m_PathID"), Some(&Val::Int(5)));
        assert_eq!(field(&items[1], "m_PathID"), Some(&Val::Int(0)));
    }

    #[test]
    fn an_unsigned_path_id_names_the_same_object() {
        let mut value = Val::Obj(vec![(
            "m_Script".to_string(),
            Val::Obj(vec![
                ("m_FileID".to_string(), Val::UInt(0)),
                ("m_PathID".to_string(), Val::UInt(11)),
            ]),
        )]);
        let (changed, _, _) = rewrite_all(&mut value, 3, &[], &[(3, 11)]);

        assert!(changed);
    }

    #[test]
    fn an_object_without_both_ids_is_not_a_reference() {
        let fields = vec![("m_FileID".to_string(), Val::Int(1))];
        assert_eq!(reference_of(&fields), None);

        let fields = vec![
            ("m_FileID".to_string(), Val::Int(-1)),
            ("m_PathID".to_string(), Val::Int(4)),
        ];
        assert_eq!(reference_of(&fields), Some((-1, 4)));
        assert_eq!(resolve_reference(0, &[Some(1)], -1, 4), None);
        assert_eq!(resolve_reference(0, &[], 1, 4), None);
    }

    #[test]
    fn the_name_is_found_for_a_callback() {
        let value = Val::Obj(vec![("m_Name".to_string(), Val::Str("Mesh".to_string()))]);
        assert_eq!(name_of(&value).as_deref(), Some("Mesh"));
        assert_eq!(name_of(&Val::Int(1)), None);
    }
}
