//! Single-object views of a [`SerializedFile`]: read a value, replace the body.

use super::{ObjectEntry, SerializedFile};
use crate::value::Val;
use crate::writer::Writer;
use anyhow::{bail, Context, Result};

/// A read-only view of one object.
#[derive(Clone, Copy)]
pub struct Object<'a> {
    file: &'a SerializedFile,
    entry: &'a ObjectEntry,
}

impl<'a> Object<'a> {
    /// The object's table row.
    pub fn entry(&self) -> &'a ObjectEntry {
        self.entry
    }

    /// The object's path id.
    pub fn path_id(&self) -> i64 {
        self.entry.path_id
    }

    /// The object's class id.
    pub fn class_id(&self) -> i32 {
        self.entry.class_id
    }

    /// The object's current body (a replacement when one was set).
    pub fn bytes(&self) -> Option<&'a [u8]> {
        self.file.object_bytes(self.entry)
    }

    /// Parse the object through its type tree.
    pub fn read_val(&self) -> Result<Val> {
        self.file.read_object(self.entry)
    }
}

/// A mutable view of one object: replace its body with raw bytes or a new [`Val`].
pub struct ObjectMut<'a> {
    file: &'a mut SerializedFile,
    index: usize,
}

impl ObjectMut<'_> {
    /// The object's table row (its size reflects a replacement).
    pub fn entry(&self) -> &ObjectEntry {
        &self.file.objects[self.index]
    }

    /// The object's current body.
    pub fn bytes(&self) -> Option<&[u8]> {
        self.file.object_bytes(self.entry())
    }

    /// Parse the object through its type tree.
    pub fn read_val(&self) -> Result<Val> {
        self.file.read_object(self.entry())
    }

    /// Replace the object's body. The table size follows; the offset is recomputed on write.
    pub fn replace_bytes(&mut self, body: Vec<u8>) -> Result<()> {
        let size = u32::try_from(body.len()).context("object body larger than 4 GiB")?;
        let entry = &mut self.file.objects[self.index];
        entry.byte_size = size;
        let path_id = entry.path_id;
        self.file.replaced.insert(path_id, body);
        Ok(())
    }

    /// Serialize `value` through the object's own type tree and use it as the new body.
    pub fn set_val(&mut self, value: &Val) -> Result<()> {
        let body = self.file.encode_object(self.entry(), value)?;
        self.replace_bytes(body)
    }
}

impl SerializedFile {
    /// A read-only view of the object with `path_id`.
    pub fn object(&self, path_id: i64) -> Option<Object<'_>> {
        let entry = self.objects.iter().find(|o| o.path_id == path_id)?;
        Some(Object { file: self, entry })
    }

    /// A mutable view of the object with `path_id`.
    pub fn object_mut(&mut self, path_id: i64) -> Option<ObjectMut<'_>> {
        let index = self.objects.iter().position(|o| o.path_id == path_id)?;
        Some(ObjectMut { file: self, index })
    }

    /// Serialize `value` as the body of `obj` by walking the object's type tree: the
    /// inverse of [`SerializedFile::read_object`].
    pub fn encode_object(&self, obj: &ObjectEntry, value: &Val) -> Result<Vec<u8>> {
        let Some(tree) = self.type_tree_of(obj) else {
            bail!("object {} has no type tree", obj.path_id);
        };
        let mut w = Writer::new();
        w.set_little_endian(!self.big_endian);
        tree.write_root(&mut w, value)
            .with_context(|| format!("object {} (class {})", obj.path_id, obj.class_id))?;
        Ok(w.into_vec())
    }
}
