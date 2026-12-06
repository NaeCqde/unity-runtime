//! Serializing a [`SerializedFile`]: header, metadata and the object data section.
//!
//! Everything that is not edited is written back as stored: type trees (their original
//! bytes), the gap between metadata and data, the padding between objects and the bytes
//! after the last object. Edited objects move; the padding rule for them is Unity's: each
//! object starts on an 8-byte boundary.

use super::SerializedFile;
use crate::stype::{write_tree_blob, write_type};
use crate::value::Val;
use crate::version;
use crate::writer::Writer;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::ops::Range;

/// Unity starts every object body on a multiple of this many bytes.
const OBJECT_ALIGN: u64 = 8;

/// Replace the body of one object with a new value (serialized through its own type tree).
#[derive(Clone, Debug)]
pub struct ObjectEdit {
    /// The object to change.
    pub path_id: i64,
    /// The new field tree.
    pub value: Val,
}

/// What goes between two consecutive object bodies.
enum Pad {
    /// The original bytes of this range of the data section.
    Copy(Range<usize>),
    /// Zero padding.
    Zeros(usize),
}

struct Step {
    pads: Vec<Pad>,
    index: usize,
}

struct Plan {
    steps: Vec<Step>,
    starts: Vec<u64>,
    sizes: Vec<u32>,
    tail: Vec<Range<usize>>,
    data_len: usize,
}

/// The parts of `range` that are not covered by a removed object's extent.
fn without_removed(range: Range<usize>, removed: &[(usize, usize)]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = range.start;
    for &(start, len) in removed {
        let end = start.saturating_add(len);
        if end <= at || start >= range.end {
            continue;
        }
        if start > at {
            out.push(at..start.min(range.end));
        }
        at = end.max(at);
        if at >= range.end {
            break;
        }
    }
    if at < range.end {
        out.push(at..range.end);
    }
    out
}

impl SerializedFile {
    /// Serialize the file. Without edits the result is byte-identical to the parsed file
    /// (replacement bodies set through [`super::ObjectMut`] are included).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.write_with(&[])
    }

    /// Serialize the file with some objects replaced; the file itself is not changed.
    pub fn write_with(&self, edits: &[ObjectEdit]) -> Result<Vec<u8>> {
        let mut bodies: HashMap<i64, Vec<u8>> = HashMap::new();
        for edit in edits {
            let obj = self
                .objects
                .iter()
                .find(|o| o.path_id == edit.path_id)
                .with_context(|| format!("no object with path id {}", edit.path_id))?;
            bodies.insert(edit.path_id, self.encode_object(obj, &edit.value)?);
        }
        let plan = self.plan(&bodies)?;
        let header_len = if self.version >= 22 { 48 } else { 20 };
        let mut w = Writer::with_capacity(self.range.len() + 4096);
        w.zeros(header_len);
        self.write_metadata(&mut w, &plan)?;
        let meta_end = w.len();
        let data_offset = if meta_end == self.metadata_end {
            let end = usize::try_from(self.data_offset).context("data offset")?;
            w.bytes(self.raw().get(meta_end..end).context("metadata gap")?);
            self.data_offset
        } else {
            w.align(16);
            w.len() as u64
        };
        let data = self.raw().get(usize::try_from(self.data_offset)?..);
        for step in &plan.steps {
            for pad in &step.pads {
                match pad {
                    Pad::Copy(r) => {
                        w.bytes(data.and_then(|d| d.get(r.clone())).context("padding")?)
                    }
                    Pad::Zeros(n) => w.zeros(*n),
                }
            }
            w.bytes(self.body(step.index, &bodies, data)?);
        }
        for range in &plan.tail {
            w.bytes(
                data.and_then(|d| d.get(range.clone()))
                    .context("tail")?,
            );
        }
        debug_assert_eq!(w.len() as u64, data_offset + plan.data_len as u64);
        // Unity stores the metadata size without the header, short of the span it covers by
        // the skew the file was read with: nothing in the editors' format-8 bundles, eight
        // in their format-7 ones (a header that declares `dataOffset - 20` is rejected as
        // "Invalid serialized file header"). Keeping the skew reproduces the original header
        // byte for byte and follows the target version after a retarget.
        let skew = self.metadata_skew.max(0) as u64;
        let metadata_size = data_offset
            .saturating_sub(header_len as u64)
            .saturating_sub(skew);
        self.patch_header(&mut w, metadata_size, data_offset)?;
        Ok(w.into_vec())
    }

    /// The body to write for object `i`: edit, then replacement, then the stored bytes.
    fn body<'a>(
        &'a self,
        i: usize,
        edits: &'a HashMap<i64, Vec<u8>>,
        data: Option<&'a [u8]>,
    ) -> Result<&'a [u8]> {
        let path_id = self.objects[i].path_id;
        if let Some(b) = edits.get(&path_id).or_else(|| self.replaced.get(&path_id)) {
            return Ok(b);
        }
        let (start, size) = self.extents[i];
        let start = usize::try_from(start)?;
        data.and_then(|d| d.get(start..start + size as usize))
            .with_context(|| format!("object {path_id} lies outside its file"))
    }

    fn body_len(&self, i: usize, edits: &HashMap<i64, Vec<u8>>) -> Result<u32> {
        let path_id = self.objects[i].path_id;
        match edits.get(&path_id).or_else(|| self.replaced.get(&path_id)) {
            Some(b) => u32::try_from(b.len()).context("object body larger than 4 GiB"),
            None => Ok(self.extents[i].1),
        }
    }

    fn plan(&self, edits: &HashMap<i64, Vec<u8>>) -> Result<Plan> {
        let n = self.objects.len();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (self.extents[i].0, i));
        let mut plan = Plan {
            steps: Vec::with_capacity(n),
            starts: vec![0; n],
            sizes: vec![0; n],
            tail: Vec::new(),
            data_len: 0,
        };
        let stored_len = self.raw().len().saturating_sub(self.data_offset as usize);
        let mut removed: Vec<(usize, usize)> = self
            .removed_extents
            .iter()
            .filter_map(|&(start, size)| {
                Some((
                    usize::try_from(start).ok()?,
                    usize::try_from(size).ok()?,
                ))
            })
            .collect();
        removed.sort_unstable();
        let mut prev_end = 0u64;
        let mut cursor = 0u64;
        for &i in &order {
            let (start, size) = self.extents[i];
            if start < prev_end {
                bail!(
                    "object {} overlaps the previous object; cannot rewrite",
                    self.objects[i].path_id
                );
            }
            let gap = usize::try_from(prev_end)?..usize::try_from(start)?;
            let kept = without_removed(gap.clone(), &removed);
            let kept_len: usize = kept.iter().map(Range::len).sum();
            let shift = cursor as i64 - prev_end as i64;
            let removed_in_gap = i64::try_from(gap.len() - kept_len).unwrap_or(i64::MAX);
            let pads = if start % OBJECT_ALIGN != 0
                || (shift - removed_in_gap) % OBJECT_ALIGN as i64 == 0
            {
                cursor += kept_len as u64;
                kept.into_iter().map(Pad::Copy).collect()
            } else {
                let zeros = (cursor.next_multiple_of(OBJECT_ALIGN) - cursor) as usize;
                cursor += zeros as u64;
                vec![Pad::Zeros(zeros)]
            };
            plan.starts[i] = cursor;
            plan.sizes[i] = self.body_len(i, edits)?;
            cursor += u64::from(plan.sizes[i]);
            prev_end = start + u64::from(size);
            plan.steps.push(Step { pads, index: i });
        }
        let tail_start = usize::try_from(prev_end)?.min(stored_len);
        plan.tail = without_removed(tail_start..stored_len, &removed);
        let tail_len: usize = plan.tail.iter().map(Range::len).sum();
        plan.data_len = cursor as usize + tail_len;
        Ok(plan)
    }

    fn write_metadata(&self, w: &mut Writer, plan: &Plan) -> Result<()> {
        w.set_little_endian(!self.big_endian);
        w.cstr(&self.unity_version);
        w.i32(self.target_platform);
        w.bool(self.enable_type_tree);
        w.count(self.types.len())?;
        for t in &self.types {
            write_type(w, t, self.version, self.enable_type_tree, false)?;
        }
        w.count(self.objects.len())?;
        for (i, o) in self.objects.iter().enumerate() {
            w.align(4);
            w.i64(o.path_id);
            if self.version >= 22 {
                w.i64(plan.starts[i] as i64);
            } else {
                w.u32(u32::try_from(plan.starts[i]).context("object offset exceeds 32 bits")?);
            }
            w.u32(plan.sizes[i]);
            w.i32(o.type_id);
        }
        w.count(self.scripts.len())?;
        for (file, id) in &self.scripts {
            w.i32(*file);
            w.align(4);
            w.i64(*id);
        }
        w.count(self.externals.len())?;
        for e in &self.externals {
            w.cstr(&e.temp_path);
            w.bytes(&e.guid);
            w.i32(e.kind);
            w.cstr(&e.path);
        }
        if self.version >= 20 {
            w.count(self.ref_types.len())?;
            for t in &self.ref_types {
                write_type(w, t, self.version, self.enable_type_tree, true)?;
            }
        }
        if self.version >= version::SHARED_SUBTREES {
            w.count(self.shared_subtrees.len())?;
            for s in &self.shared_subtrees {
                write_tree_blob(w, &s.hash, &s.bytes)?;
            }
        }
        w.cstr(&self.user_information);
        Ok(())
    }

    /// Fill in the big-endian header now that sizes and offsets are known.
    fn patch_header(&self, w: &mut Writer, metadata_size: u64, data_offset: u64) -> Result<()> {
        let total = w.len() as u64;
        let mut h = Writer::new();
        if self.version >= 22 {
            h.be_u32(0);
            h.be_u32(0);
        } else {
            h.be_u32(u32::try_from(metadata_size).context("metadata size")?);
            h.be_u32(u32::try_from(total).context("file size exceeds 32 bits")?);
        }
        h.be_i32(self.version);
        h.be_u32(if self.version >= 22 {
            0
        } else {
            u32::try_from(data_offset).context("data offset exceeds 32 bits")?
        });
        h.u8(u8::from(self.big_endian));
        h.bytes(&self.reserved);
        if self.version >= 22 {
            h.be_u32(u32::try_from(metadata_size).context("metadata size")?);
            h.be_i64(total as i64);
            h.be_i64(data_offset as i64);
            h.bytes(&self.header_unknown);
        }
        let head = h.into_vec();
        w.as_mut_slice()
            .get_mut(..head.len())
            .context("header outside the buffer")?
            .copy_from_slice(&head);
        Ok(())
    }
}
