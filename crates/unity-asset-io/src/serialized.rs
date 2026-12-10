//! A `SerializedFile` (the `CAB-*` node of a bundle): header, type table, object table.

use crate::class_ids;
use crate::reader::Reader;
use crate::stype::{SerializedType, SharedSubtree};
use crate::typetree::TypeTree;
use crate::value::Val;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

mod mutate;
mod object;
mod parse;
mod write;

pub use object::{Object, ObjectMut};
pub use write::ObjectEdit;

/// One row of the object table.
#[derive(Clone, Debug)]
pub struct ObjectEntry {
    /// The object's id inside its file.
    pub path_id: i64,
    /// Offset of the object's bytes, relative to the file's data section.
    pub byte_start: u64,
    /// Size of the object's bytes.
    pub byte_size: u32,
    /// Index into the file's type table.
    pub type_id: i32,
    /// Unity class id (`1` GameObject, `28` Texture2D, ...).
    pub class_id: i32,
}

/// A reference to another SerializedFile.
#[derive(Clone, Debug)]
pub struct External {
    /// The path Unity recorded, e.g. `archive:/CAB-x/CAB-x` or `Library/unity default resources`.
    pub path: String,
    /// The legacy temporary path string stored before the GUID (empty in practice).
    pub temp_path: String,
    /// The referenced file's GUID (all zeros for bundle-internal references).
    pub guid: [u8; 16],
    /// The reference kind (`0` asset, `1` serialized, `2` meta, `3` non-asset).
    pub kind: i32,
}

/// The result of reading an object together with how much of it the type tree consumed.
#[derive(Clone, Debug)]
pub struct ObjectRead {
    /// The parsed field tree.
    pub value: Val,
    /// Bytes consumed by the type tree.
    pub consumed: usize,
    /// Bytes the object table says the object occupies.
    pub size: usize,
}

impl ObjectRead {
    /// Bytes left over after the type tree finished (non-zero means a layout mismatch).
    pub fn trailing(&self) -> usize {
        self.size.saturating_sub(self.consumed)
    }
}

/// A parsed SerializedFile. Cheap to clone-free borrow; object bytes are shared with the
/// bundle's decompressed stream.
#[derive(Clone, Debug)]
pub struct SerializedFile {
    node_name: String,
    version: i32,
    unity_version: String,
    target_platform: i32,
    enable_type_tree: bool,
    big_endian: bool,
    reserved: [u8; 3],
    header_unknown: [u8; 8],
    metadata_size: u64,
    /// `data_offset - header_len - metadata_size` as read: Unity declares a metadata size
    /// that stops short of `data_offset`, leaving the alignment padding out (0 in the
    /// editors' format-8 bundles, 8 in their format-7 ones, 6 or 7 in two hand-made
    /// samples). Keeping the difference reproduces the original header byte for byte.
    metadata_skew: i64,
    data_offset: u64,
    declared_size: u64,
    metadata_end: usize,
    types: Vec<SerializedType>,
    objects: Vec<ObjectEntry>,
    externals: Vec<External>,
    ref_types: Vec<SerializedType>,
    /// The shared-subtree table of a version-26+ file (empty otherwise).
    shared_subtrees: Vec<SharedSubtree>,
    scripts: Vec<(i32, i64)>,
    user_information: String,
    data: Arc<Vec<u8>>,
    range: Range<usize>,
    /// `(byte_start, byte_size)` of every object as parsed, parallel to `objects`.
    extents: Vec<(u64, u32)>,
    /// `(byte_start, byte_size)` of objects dropped by [`Self::remove`], so the writer can
    /// leave their bytes out of the data section.
    removed_extents: Vec<(u64, u32)>,
    /// Replacement bodies set through [`ObjectMut`], keyed by path id.
    replaced: HashMap<i64, Vec<u8>>,
}

impl SerializedFile {
    /// Parse a standalone SerializedFile held in `bytes`.
    pub fn from_bytes(node_name: &str, bytes: Vec<u8>) -> Result<SerializedFile> {
        let len = bytes.len();
        SerializedFile::parse_shared(node_name, Arc::new(bytes), 0..len)
    }

    /// Parse the SerializedFile at `range` of a shared byte buffer.
    pub(crate) fn parse_shared(
        node_name: &str,
        data: Arc<Vec<u8>>,
        range: Range<usize>,
    ) -> Result<SerializedFile> {
        let bytes = data.get(range.clone()).context("node outside its buffer")?;
        let mut file = parse::parse_header(node_name, bytes)?;
        file.data = Arc::clone(&data);
        file.range = range;
        Ok(file)
    }

    /// The node name (`CAB-...`) this file was stored under.
    pub fn node_name(&self) -> &str {
        &self.node_name
    }

    /// Size of the metadata section (type table, objects, externals) without the header.
    pub fn metadata_size(&self) -> u64 {
        self.metadata_size
    }

    /// How far the declared metadata size falls short of the span it covers.
    pub fn metadata_skew(&self) -> i64 {
        self.metadata_skew
    }

    /// SerializedFile format version.
    pub fn version(&self) -> i32 {
        self.version
    }

    /// Unity engine version that wrote the file, e.g. `2022.3.22f1`.
    pub fn unity_version(&self) -> &str {
        &self.unity_version
    }

    /// Build target platform id.
    pub fn target_platform(&self) -> i32 {
        self.target_platform
    }

    /// `true` when the file carries type trees.
    pub fn has_type_trees(&self) -> bool {
        self.enable_type_tree
    }

    /// `true` when the file's numbers are little-endian (everything but old console builds).
    /// The endianness is not in the type tree, so a reader of raw buffers (vertex or index
    /// data inside a `Mesh`) has to ask for it here.
    pub fn is_little_endian(&self) -> bool {
        !self.big_endian
    }

    /// The type table.
    pub fn types(&self) -> &[SerializedType] {
        &self.types
    }

    /// The shared-subtree table (SerializedFile version 26+; empty for older files).
    pub fn shared_subtrees(&self) -> &[SharedSubtree] {
        &self.shared_subtrees
    }

    /// The object table.
    pub fn objects(&self) -> &[ObjectEntry] {
        &self.objects
    }

    /// References to other SerializedFiles.
    pub fn externals(&self) -> &[External] {
        &self.externals
    }

    /// `(local file index, local path id)` of each entry of the script table.
    pub fn scripts(&self) -> &[(i32, i64)] {
        &self.scripts
    }

    /// The free-form user information string.
    pub fn user_information(&self) -> &str {
        &self.user_information
    }

    /// The file's raw bytes.
    pub fn raw(&self) -> &[u8] {
        self.data.get(self.range.clone()).unwrap_or(&[])
    }

    /// The raw bytes of one object, or `None` when the table points outside the file.
    pub fn object_bytes(&self, obj: &ObjectEntry) -> Option<&[u8]> {
        if let Some(body) = self.replaced.get(&obj.path_id) {
            return Some(body);
        }
        self.original_bytes(obj)
    }

    /// Drop objects from this file: their bodies are not written again, and the metadata
    /// (the object table) is rebuilt without them.
    ///
    /// References to them are left alone: a caller that wants a consistent file nulls those
    /// first (see [`Bundle::delete_objects`]). Returns how many entries went.
    pub fn remove(&mut self, path_ids: &[i64]) -> usize {
        let objects = std::mem::take(&mut self.objects);
        let extents = std::mem::take(&mut self.extents);
        let mut removed = 0;
        let mut kept_objects = Vec::with_capacity(objects.len());
        let mut kept_extents = Vec::with_capacity(extents.len());
        for (object, extent) in objects.into_iter().zip(extents) {
            if path_ids.contains(&object.path_id) {
                self.replaced.remove(&object.path_id);
                self.removed_extents.push(extent);
                removed += 1;
            } else {
                kept_objects.push(object);
                kept_extents.push(extent);
            }
        }
        self.objects = kept_objects;
        self.extents = kept_extents;
        removed
    }

    /// The object's bytes as stored in the parsed file, ignoring [`ObjectMut`] replacements.
    fn original_bytes(&self, obj: &ObjectEntry) -> Option<&[u8]> {
        let start = self.data_offset.checked_add(obj.byte_start)?;
        let start = usize::try_from(start).ok()?;
        let end = start.checked_add(obj.byte_size as usize)?;
        self.raw().get(start..end)
    }

    /// The type-table entry of an object.
    pub fn type_of(&self, obj: &ObjectEntry) -> Option<&SerializedType> {
        self.types.get(usize::try_from(obj.type_id).ok()?)
    }

    /// The type tree of the first type with `class_id` that has one.
    ///
    /// `MonoBehaviour` (114) has one type per script; use [`Self::type_tree_of`] to get the
    /// tree an individual object was written with.
    pub fn type_tree(&self, class_id: i32) -> Option<&TypeTree> {
        self.types
            .iter()
            .filter(|t| t.class_id == class_id)
            .find_map(|t| t.tree.as_ref())
    }

    /// The type tree an object was written with.
    pub fn type_tree_of(&self, obj: &ObjectEntry) -> Option<&TypeTree> {
        self.type_of(obj)?.tree.as_ref()
    }

    /// The display name of an object's class: the type tree root name, else Unity's
    /// well-known name, else `Class<id>`.
    pub fn class_name(&self, class_id: i32) -> String {
        let from_tree = self
            .type_tree(class_id)
            .map(|t| t.type_name())
            .filter(|n| !n.is_empty() && *n != "object");
        match from_tree.or_else(|| class_ids::class_name(class_id)) {
            Some(n) => n.to_owned(),
            None => format!("Class{class_id}"),
        }
    }

    /// Object count per class id.
    pub fn class_counts(&self) -> BTreeMap<i32, usize> {
        let mut counts = BTreeMap::new();
        for o in &self.objects {
            *counts.entry(o.class_id).or_default() += 1;
        }
        counts
    }

    fn body_reader(&self, obj: &ObjectEntry) -> Result<Reader<'_>> {
        let body = self
            .object_bytes(obj)
            .with_context(|| format!("object {} lies outside its SerializedFile", obj.path_id))?;
        let mut r = Reader::new(body);
        r.set_little_endian(!self.big_endian);
        Ok(r)
    }

    /// Fully parse one object through its type tree.
    pub fn read_object(&self, obj: &ObjectEntry) -> Result<Val> {
        Ok(self.read_object_checked(obj)?.value)
    }

    /// Fully parse one object and report how many of its bytes the type tree consumed.
    /// Unity writes bodies exactly, so a non-zero [`ObjectRead::trailing`] flags a mismatch.
    pub fn read_object_checked(&self, obj: &ObjectEntry) -> Result<ObjectRead> {
        let tree = self
            .type_tree_of(obj)
            .with_context(|| format!("object {} has no type tree", obj.path_id))?;
        let mut r = self.body_reader(obj)?;
        let value = tree
            .read_root(&mut r)
            .with_context(|| format!("object {} (class {})", obj.path_id, obj.class_id))?;
        Ok(ObjectRead {
            value,
            consumed: r.pos(),
            size: r.len(),
        })
    }

    /// The `m_Name` of an object, reading only the fields up to it. `None` when the class
    /// has no `m_Name` or has no type tree.
    pub fn object_name(&self, obj: &ObjectEntry) -> Option<String> {
        let tree = self.type_tree_of(obj)?;
        let has_name = tree
            .root()?
            .children
            .iter()
            .any(|&c| tree.node(c).is_some_and(|n| n.name == "m_Name"));
        if !has_name {
            return None;
        }
        let mut r = self.body_reader(obj).ok()?;
        let v = tree.read_until(&mut r, "m_Name").ok()?;
        v.get("m_Name")?.as_str().map(str::to_owned)
    }

    /// Structural problems that do not stop parsing: size mismatches, overlong metadata,
    /// objects outside the file. Empty for a well-formed file.
    pub fn layout_issues(&self) -> Vec<String> {
        let mut issues = Vec::new();
        let len = self.raw().len() as u64;
        if self.declared_size != len {
            issues.push(format!(
                "{}: header declares {} bytes but the node holds {len}",
                self.node_name, self.declared_size
            ));
        }
        if self.metadata_end as u64 > self.data_offset {
            issues.push(format!(
                "{}: metadata ends at {} but data starts at {}",
                self.node_name, self.metadata_end, self.data_offset
            ));
        } else if self.data_offset - self.metadata_end as u64 >= 16 {
            issues.push(format!(
                "{}: {} unexplained bytes between metadata and data",
                self.node_name,
                self.data_offset - self.metadata_end as u64
            ));
        }
        let outside = self
            .objects
            .iter()
            .filter(|o| self.object_bytes(o).is_none())
            .count();
        if outside > 0 {
            issues.push(format!(
                "{}: {outside} objects lie outside the file",
                self.node_name
            ));
        }
        issues
    }
}
