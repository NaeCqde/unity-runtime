//! Resolving `PPtr`s to objects of a [`Bundle`] and reading them as typed classes.

use crate::fields::Model;
use crate::types::PPtr;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use unity_asset_io::{Bundle, ObjectEntry, SerializedFile, Val};

/// A typed class backed by one Unity class id.
pub trait Class: Model {
    /// The Unity class id this type models (the first, for types covering several).
    const CLASS_ID: i32;

    /// Whether objects of `class_id` can be read as this type (defaults to an exact match).
    fn accepts(class_id: i32) -> bool {
        class_id == Self::CLASS_ID
    }
}

/// One object of a bundle: its file, its table entry and read helpers.
#[derive(Clone, Copy, Debug)]
pub struct Object<'a> {
    /// Index of the owning SerializedFile in [`Bundle::files`].
    pub file_index: usize,
    /// The owning SerializedFile.
    pub file: &'a SerializedFile,
    /// The object's table entry.
    pub entry: &'a ObjectEntry,
}

impl<'a> Object<'a> {
    /// The object's path id.
    pub fn path_id(&self) -> i64 {
        self.entry.path_id
    }

    /// The object's Unity class id.
    pub fn class_id(&self) -> i32 {
        self.entry.class_id
    }

    /// The class name (`Texture2D`, `MonoBehaviour`, ...).
    pub fn class_name(&self) -> String {
        self.file.class_name(self.entry.class_id)
    }

    /// The `m_Name`, when the class has one.
    pub fn name(&self) -> Option<String> {
        self.file.object_name(self.entry)
    }

    /// Parse the object into the generic field tree.
    pub fn read(&self) -> Result<Val> {
        self.file.read_object(self.entry)
    }

    /// Parse the object as the typed class `T`, checking the class id.
    pub fn typed<T: Class>(&self) -> Result<T> {
        if !T::accepts(self.class_id()) {
            bail!(
                "object {} is class {} ({}), expected {}",
                self.path_id(),
                self.class_id(),
                self.class_name(),
                T::CLASS_ID
            );
        }
        let v = self.read()?;
        T::from_val(&v)
            .with_context(|| format!("object {} ({})", self.path_id(), self.class_name()))
    }
}

/// Resolves `PPtr`s against all SerializedFiles of a bundle.
pub struct Resolver<'a> {
    bundle: &'a Bundle,
    index: Vec<HashMap<i64, usize>>,
}

impl<'a> Resolver<'a> {
    /// Index every object of the bundle by `(file, path id)`.
    pub fn new(bundle: &'a Bundle) -> Resolver<'a> {
        let index = bundle
            .files()
            .iter()
            .map(|f| {
                f.objects()
                    .iter()
                    .enumerate()
                    .map(|(i, o)| (o.path_id, i))
                    .collect()
            })
            .collect();
        Resolver { bundle, index }
    }

    /// The bundle being resolved against.
    pub fn bundle(&self) -> &'a Bundle {
        self.bundle
    }

    /// The object with `path_id` inside file `file_index`.
    pub fn find(&self, file_index: usize, path_id: i64) -> Option<Object<'a>> {
        let file = self.bundle.files().get(file_index)?;
        let idx = *self.index.get(file_index)?.get(&path_id)?;
        Some(Object {
            file_index,
            file,
            entry: file.objects().get(idx)?,
        })
    }

    /// Follow `ptr` as seen from file `from_file`. Fails for null pointers and for
    /// pointers into SerializedFiles that are not part of the bundle.
    pub fn resolve(&self, from_file: usize, ptr: PPtr) -> Result<Object<'a>> {
        if ptr.is_null() {
            bail!("null PPtr");
        }
        let target = self.target_file(from_file, ptr.file_id)?;
        self.find(target, ptr.path_id)
            .ok_or_else(|| anyhow!("no object {} in file {target}", ptr.path_id))
    }

    /// Follow `ptr` as seen from file `from_file`, or `None`.
    ///
    /// The same as [`Self::resolve`] for tools that follow optional links (`m_Father`,
    /// `m_GameObject`, `m_Skeleton`): a null pointer, or one into a file that is not part of the
    /// bundle, is `None` instead of an error.
    pub fn resolve_opt(&self, from_file: usize, ptr: PPtr) -> Option<Object<'a>> {
        if ptr.is_null() {
            return None;
        }
        let target = self.target_file(from_file, ptr.file_id).ok()?;
        self.find(target, ptr.path_id)
    }

    fn target_file(&self, from_file: usize, file_id: i32) -> Result<usize> {
        if file_id == 0 {
            return Ok(from_file);
        }
        let file = self
            .bundle
            .files()
            .get(from_file)
            .ok_or_else(|| anyhow!("file index {from_file} out of range"))?;
        let ext = usize::try_from(file_id - 1)
            .ok()
            .and_then(|i| file.externals().get(i))
            .ok_or_else(|| anyhow!("external file id {file_id} out of range"))?;
        self.bundle
            .files()
            .iter()
            .position(|f| ext.path.ends_with(f.node_name()))
            .ok_or_else(|| anyhow!("external file `{}` is not in the bundle", ext.path))
    }

    /// Every object of class `class_id`, across all files, in table order.
    pub fn of_class(&self, class_id: i32) -> Vec<Object<'a>> {
        let mut out = Vec::new();
        for (file_index, file) in self.bundle.files().iter().enumerate() {
            for entry in file.objects().iter().filter(|o| o.class_id == class_id) {
                out.push(Object {
                    file_index,
                    file,
                    entry,
                });
            }
        }
        out
    }

    /// Resolve `ptr` and parse it as `T`.
    pub fn typed<T: Class>(&self, from_file: usize, ptr: PPtr) -> Result<T> {
        self.resolve(from_file, ptr)?.typed::<T>()
    }

    /// Bytes of a streamed resource, given the path Unity recorded
    /// (`archive:/CAB-x/CAB-x.resS`); only the last path segment is used.
    pub fn resource(&self, path: &str) -> Option<&'a [u8]> {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.bundle.resource(name)
    }
}
