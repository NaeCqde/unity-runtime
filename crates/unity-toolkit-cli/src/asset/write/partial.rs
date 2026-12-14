//! Byte ranges: which ones a write may touch, and how they are written in place.
//!
//! A command that knows what it changed (`set` records the spans its splicer produced) hands
//! the ranges over as [`Edit`]s. [`plan_edits`] turns them into the ranges of a partial write,
//! or says the edit cannot be spliced; [`Sink`] is the target side, so the decision is tested
//! without touching a disk.

use super::Report;
use crate::asset::error::CliError;
use anyhow::{Context, Result};

/// One changed byte range: `old_len` bytes at `offset` become `new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// Byte offset in the file being written.
    pub offset: u64,
    /// Length of the range in the file as it is now.
    pub old_len: usize,
    /// The bytes the range must hold afterwards.
    pub new: Vec<u8>,
}

impl Edit {
    /// An edit that replaces `old_len` bytes at `offset` with `new`.
    #[cfg(test)]
    pub fn new(offset: u64, old_len: usize, new: impl Into<Vec<u8>>) -> Edit {
        Edit {
            offset,
            old_len,
            new: new.into(),
        }
    }

    /// Whether the edit keeps the length of the range (and so can be written in place).
    pub fn keeps_length(&self) -> bool {
        self.old_len == self.new.len()
    }
}

/// The single byte range that turns `original` into `new`, or `None` when they are equal.
///
/// The common prefix and suffix are dropped, so a text edit becomes the range the editor
/// changed. The cut points are moved back to character boundaries, so the range never splits a
/// UTF-8 sequence.
pub fn text_edit(original: &str, new: &str) -> Option<Edit> {
    if original == new {
        return None;
    }
    let old = original.as_bytes();
    let fresh = new.as_bytes();
    let mut prefix = 0;
    while prefix < old.len() && prefix < fresh.len() && old[prefix] == fresh[prefix] {
        prefix += 1;
    }
    while !original.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < fresh.len() - prefix
        && old[old.len() - 1 - suffix] == fresh[fresh.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while !original.is_char_boundary(old.len() - suffix)
        || !new.is_char_boundary(fresh.len() - suffix)
    {
        suffix -= 1;
    }
    Some(Edit {
        offset: prefix as u64,
        old_len: old.len() - prefix - suffix,
        new: fresh[prefix..fresh.len() - suffix].to_vec(),
    })
}

/// Ranges that turn the file at `source` into the new bytes.
///
/// A partial write is only allowed onto `source` itself: the ranges are byte offsets measured
/// against that file. Anything else is written whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edits {
    /// The file the ranges were computed from.
    pub source: std::path::PathBuf,
    /// The changed ranges, in file order.
    pub edits: Vec<Edit>,
}

impl Edits {
    /// The ranges that turn `source` into `new`, when `original` is `source` as text.
    pub fn from_text(source: &std::path::Path, original: &str, new: &str) -> Option<Edits> {
        let edit = text_edit(original, new)?;
        Some(Edits {
            source: source.to_path_buf(),
            edits: vec![edit],
        })
    }
}

/// The ranges a partial write would touch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Ranges to write, in file order, adjacent ones merged.
    pub ranges: Vec<(u64, Vec<u8>)>,
    /// Whether the edit set cannot be written range by range (some range changes length).
    pub full: bool,
}

/// Turn `edits` into the ranges of a partial write, or say the whole file has to be rewritten.
///
/// The edits must be in file order and must not overlap; adjacent ranges are merged. A range
/// that runs past `file_len` is an internal error: the splicer produced an offset that cannot
/// exist in the file it was given.
pub fn plan_edits(edits: &[Edit], file_len: u64) -> Result<Plan> {
    if edits.iter().any(|e| !e.keeps_length()) {
        return Ok(Plan {
            ranges: Vec::new(),
            full: true,
        });
    }
    let mut ranges: Vec<(u64, Vec<u8>)> = Vec::with_capacity(edits.len());
    let mut end = 0u64;
    for edit in edits {
        let offset_end = edit.offset + edit.new.len() as u64;
        if offset_end > file_len {
            return Err(anyhow::Error::new(CliError::internal(format!(
                "edit at {}..{} is outside the {file_len}-byte file",
                edit.offset, offset_end
            ))));
        }
        if edit.offset < end {
            return Err(anyhow::Error::new(CliError::internal(format!(
                "edit at {}..{} overlaps the previous range ending at {end}",
                edit.offset, offset_end
            ))));
        }
        match ranges.last_mut() {
            Some((start, bytes)) if *start + bytes.len() as u64 == edit.offset => {
                bytes.extend_from_slice(&edit.new);
                end = offset_end;
            }
            _ => {
                ranges.push((edit.offset, edit.new.clone()));
                end = offset_end;
            }
        }
    }
    Ok(Plan {
        ranges,
        full: false,
    })
}

/// The write side of a target, so that the partial/full decision can be tested without a disk.
pub trait Sink {
    /// Write `bytes` at `offset`, leaving every other byte of the target alone.
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()>;
    /// Write `bytes` from the start of the target, replacing its content.
    #[cfg(test)]
    fn write_all(&mut self, bytes: &[u8]) -> Result<()>;
    /// Flush the target to stable storage.
    fn sync(&mut self) -> Result<()>;
}

/// The planned ranges that still differ from what `file` holds, in file order.
pub(crate) fn stale_ranges(
    file: &std::fs::File,
    ranges: &[(u64, Vec<u8>)],
) -> std::io::Result<Vec<(u64, Vec<u8>)>> {
    let mut stale = Vec::with_capacity(ranges.len());
    for (offset, bytes) in ranges {
        let current = read_at(file, *offset, bytes.len())?;
        if current != *bytes {
            stale.push((*offset, bytes.clone()));
        }
    }
    Ok(stale)
}

/// Read `len` bytes at `offset` without moving the file's own offset.
#[cfg(unix)]
fn read_at(file: &std::fs::File, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::FileExt;
    let mut bytes = vec![0u8; len];
    let mut read = 0;
    while read < len {
        match file.read_at(&mut bytes[read..], offset + read as u64)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => read += n,
        }
    }
    Ok(bytes)
}

/// Read `len` bytes at `offset` without moving the file's own offset.
#[cfg(not(unix))]
fn read_at(file: &std::fs::File, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = file.try_clone()?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Write the planned ranges into an open target, and report what was written.
pub fn apply_partial(sink: &mut dyn Sink, ranges: &[(u64, Vec<u8>)]) -> Result<Report> {
    if ranges.is_empty() {
        return Ok(Report::untouched());
    }
    let mut report = Report {
        bytes_written: 0,
        partial: true,
        ranges: Vec::with_capacity(ranges.len()),
        unchanged: false,
    };
    for (offset, bytes) in ranges {
        sink.write_at(*offset, bytes)
            .with_context(|| format!("writing {offset}..{}", offset + bytes.len() as u64))?;
        report.bytes_written += bytes.len();
        report.ranges.push((*offset, bytes.len()));
    }
    sink.sync()?;
    Ok(report)
}

/// The full/partial branch, over any [`Sink`]: `full` rewrites the target, otherwise only the
/// planned ranges are written.
#[cfg(test)]
fn write_planned(sink: &mut dyn Sink, plan: &Plan, data: &[u8]) -> Result<Report> {
    if plan.full {
        sink.write_all(data)?;
        sink.sync()?;
        return Ok(Report::whole(data.len()));
    }
    apply_partial(sink, &plan.ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sink that remembers how it was written to and keeps its content.
    #[derive(Default)]
    struct Counting {
        ranges: Vec<(u64, Vec<u8>)>,
        wholes: Vec<Vec<u8>>,
        syncs: usize,
        content: Vec<u8>,
    }

    impl Sink for Counting {
        fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
            let offset_usize = usize::try_from(offset)?;
            let end = offset_usize + bytes.len();
            if self.content.len() < end {
                self.content.resize(end, 0);
            }
            self.content[offset_usize..end].copy_from_slice(bytes);
            self.ranges.push((offset, bytes.to_vec()));
            Ok(())
        }

        fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
            self.content = bytes.to_vec();
            self.wholes.push(bytes.to_vec());
            Ok(())
        }

        fn sync(&mut self) -> Result<()> {
            self.syncs += 1;
            Ok(())
        }
    }

    const DATA: &[u8] = b"AAAA-BBBB-CCCC";

    #[test]
    fn same_length_edits_are_written_range_by_range() {
        let edits = [Edit::new(0, 4, "aaaa"), Edit::new(10, 4, "cccc")];
        let plan = plan_edits(&edits, 14).expect("planned");
        assert!(!plan.full);
        let mut sink = Counting {
            content: DATA.to_vec(),
            ..Counting::default()
        };
        let report = write_planned(&mut sink, &plan, DATA).expect("written");
        assert!(report.partial);
        assert_eq!(report.bytes_written, 8);
        assert_eq!(report.ranges, vec![(0, 4), (10, 4)]);
        assert_eq!(sink.wholes.len(), 0, "no whole rewrite");
        assert_eq!(
            sink.ranges,
            vec![(0, b"aaaa".to_vec()), (10, b"cccc".to_vec())]
        );
        assert_eq!(sink.content, b"aaaa-BBBB-cccc");
        assert_eq!(sink.syncs, 1);
    }

    #[test]
    fn one_length_change_forces_the_whole_file() {
        let edits = [Edit::new(0, 4, "aaaaaaa"), Edit::new(10, 4, "cccc")];
        let plan = plan_edits(&edits, 14).expect("planned");
        assert!(plan.full);
        let mut sink = Counting {
            content: DATA.to_vec(),
            ..Counting::default()
        };
        let report = write_planned(&mut sink, &plan, DATA).expect("written");
        assert!(!report.partial);
        assert_eq!(report.bytes_written, DATA.len());
        assert!(sink.ranges.is_empty(), "no range writes");
        assert_eq!(sink.wholes, vec![DATA.to_vec()]);
        assert_eq!(sink.content, DATA);
    }

    #[test]
    fn adjacent_edits_are_merged() {
        let edits = [
            Edit::new(5, 1, "x"),
            Edit::new(6, 1, "y"),
            Edit::new(8, 1, "z"),
        ];
        let plan = plan_edits(&edits, 14).expect("planned");
        assert_eq!(plan.ranges, vec![(5, b"xy".to_vec()), (8, b"z".to_vec())]);
    }

    #[test]
    fn overlapping_edits_are_refused() {
        let edits = [Edit::new(2, 4, "abcd"), Edit::new(4, 4, "efgh")];
        assert!(plan_edits(&edits, 14).is_err());
    }

    #[test]
    fn an_edit_past_the_end_is_refused() {
        let edits = [Edit::new(12, 4, "abcd")];
        assert!(plan_edits(&edits, 14).is_err());
    }

    #[test]
    fn no_edits_write_nothing() {
        let mut sink = Counting::default();
        let report = apply_partial(&mut sink, &[]).expect("nothing to do");
        assert!(report.unchanged);
        assert!(sink.ranges.is_empty());
        assert_eq!(sink.syncs, 0);
    }
}
