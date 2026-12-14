//! The type trees each editor wrote, embedded as `data/trees/<version>/<class id>.bin`.
//!
//! Every file is the 16-byte old type hash followed by the type-tree blob exactly as the
//! editor stored it (`examples/gen_trees.rs` regenerates them from one 2019.4 and one
//! 2022.3 bundle built from the same fixtures). Retargeting needs the target tree twice:
//! to encode the converted object and to write the type table of the target version.

use crate::version::Version;
use anyhow::{bail, Context, Result};
use unity_asset_io::{Reader, TypeTree};

/// A stored snapshot: the type hash the editor put in the type table and its tree blob.
pub struct Snapshot {
    /// `old_type_hash` of the target version's type-table entry.
    pub old_type_hash: [u8; 16],
    /// The raw type-tree blob (what `SerializedType::tree_bytes` holds).
    pub blob: &'static [u8],
}

impl Snapshot {
    /// Parse the blob into a [`TypeTree`] of `version`.
    pub fn tree(&self, version: Version) -> Result<TypeTree> {
        let mut r = Reader::new(self.blob);
        TypeTree::parse_blob(&mut r, version.serialized_version()).with_context(|| {
            format!(
                "type-tree snapshot for class ... of {} is malformed",
                version.label()
            )
        })
    }
}

const fn parts(raw: &'static [u8]) -> (&'static [u8], &'static [u8]) {
    if raw.len() < 16 {
        return (&[], raw);
    }
    raw.split_at(16)
}

fn bytes(version: Version, class_id: i32) -> Option<&'static [u8]> {
    Some(match (version, class_id) {
        (Version::V2019, 1) => include_bytes!("../data/trees/2019/1.bin"),
        (Version::V2022, 1) => include_bytes!("../data/trees/2022/1.bin"),
        (Version::V2019, 4) => include_bytes!("../data/trees/2019/4.bin"),
        (Version::V2022, 4) => include_bytes!("../data/trees/2022/4.bin"),
        (Version::V2019, 21) => include_bytes!("../data/trees/2019/21.bin"),
        (Version::V2022, 21) => include_bytes!("../data/trees/2022/21.bin"),
        (Version::V2019, 23) => include_bytes!("../data/trees/2019/23.bin"),
        (Version::V2022, 23) => include_bytes!("../data/trees/2022/23.bin"),
        (Version::V2019, 28) => include_bytes!("../data/trees/2019/28.bin"),
        (Version::V2022, 28) => include_bytes!("../data/trees/2022/28.bin"),
        (Version::V2019, 33) => include_bytes!("../data/trees/2019/33.bin"),
        (Version::V2022, 33) => include_bytes!("../data/trees/2022/33.bin"),
        (Version::V2019, 43) => include_bytes!("../data/trees/2019/43.bin"),
        (Version::V2022, 43) => include_bytes!("../data/trees/2022/43.bin"),
        (Version::V2019, 48) => include_bytes!("../data/trees/2019/48.bin"),
        (Version::V2022, 48) => include_bytes!("../data/trees/2022/48.bin"),
        (Version::V2019, 74) => include_bytes!("../data/trees/2019/74.bin"),
        (Version::V2022, 74) => include_bytes!("../data/trees/2022/74.bin"),
        (Version::V2019, 84) => include_bytes!("../data/trees/2019/84.bin"),
        (Version::V2022, 84) => include_bytes!("../data/trees/2022/84.bin"),
        (Version::V2019, 91) => include_bytes!("../data/trees/2019/91.bin"),
        (Version::V2022, 91) => include_bytes!("../data/trees/2022/91.bin"),
        (Version::V2019, 137) => include_bytes!("../data/trees/2019/137.bin"),
        (Version::V2022, 137) => include_bytes!("../data/trees/2022/137.bin"),
        (Version::V2019, 142) => include_bytes!("../data/trees/2019/142.bin"),
        (Version::V2022, 142) => include_bytes!("../data/trees/2022/142.bin"),
        (Version::V2019, 213) => include_bytes!("../data/trees/2019/213.bin"),
        (Version::V2022, 213) => include_bytes!("../data/trees/2022/213.bin"),
        (Version::V2019, 319) => include_bytes!("../data/trees/2019/319.bin"),
        (Version::V2022, 319) => include_bytes!("../data/trees/2022/319.bin"),
        (Version::V6000, 1) => include_bytes!("../data/trees/6000/1.bin"),
        (Version::V6000, 4) => include_bytes!("../data/trees/6000/4.bin"),
        (Version::V6000, 21) => include_bytes!("../data/trees/6000/21.bin"),
        (Version::V6000, 28) => include_bytes!("../data/trees/6000/28.bin"),
        (Version::V6000, 43) => include_bytes!("../data/trees/6000/43.bin"),
        (Version::V6000, 48) => include_bytes!("../data/trees/6000/48.bin"),
        (Version::V6000, 74) => include_bytes!("../data/trees/6000/74.bin"),
        (Version::V6000, 82) => include_bytes!("../data/trees/6000/82.bin"),
        (Version::V6000, 83) => include_bytes!("../data/trees/6000/83.bin"),
        (Version::V6000, 89) => include_bytes!("../data/trees/6000/89.bin"),
        (Version::V6000, 90) => include_bytes!("../data/trees/6000/90.bin"),
        (Version::V6000, 91) => include_bytes!("../data/trees/6000/91.bin"),
        (Version::V6000, 95) => include_bytes!("../data/trees/6000/95.bin"),
        (Version::V6000, 108) => include_bytes!("../data/trees/6000/108.bin"),
        (Version::V6000, 115) => include_bytes!("../data/trees/6000/115.bin"),
        (Version::V6000, 137) => include_bytes!("../data/trees/6000/137.bin"),
        (Version::V6000, 142) => include_bytes!("../data/trees/6000/142.bin"),
        (Version::V6000, 198) => include_bytes!("../data/trees/6000/198.bin"),
        (Version::V6000, 199) => include_bytes!("../data/trees/6000/199.bin"),
        (Version::V6000, 319) => include_bytes!("../data/trees/6000/319.bin"),
        _ => return None,
    })
}

/// The snapshot of `class_id` as `version` wrote it, if one was measured.
pub fn snapshot(version: Version, class_id: i32) -> Option<Snapshot> {
    let raw = bytes(version, class_id)?;
    let (hash, blob) = parts(raw);
    if hash.len() != 16 {
        return None;
    }
    let mut old_type_hash = [0u8; 16];
    old_type_hash.copy_from_slice(hash);
    Some(Snapshot {
        old_type_hash,
        blob,
    })
}

/// Whether a type-tree snapshot exists for `class_id`.
pub fn has(version: Version, class_id: i32) -> bool {
    bytes(version, class_id).is_some()
}

/// The parsed target tree of `class_id`, or an error naming the missing class.
pub fn tree(version: Version, class_id: i32) -> Result<TypeTree> {
    let snapshot = snapshot(version, class_id).with_context(|| {
        format!(
            "no measured type tree for class {class_id} in {}",
            version.label()
        )
    })?;
    if snapshot.blob.is_empty() {
        bail!("the type-tree snapshot for class {class_id} is empty");
    }
    snapshot.tree(version)
}

#[cfg(test)]
mod tests {
    use super::{has, snapshot, tree};
    use crate::rules;
    use crate::version::Version;

    #[test]
    fn every_measured_class_has_both_snapshots() {
        for class_id in rules::measured_classes() {
            for version in [Version::V2019, Version::V2022] {
                assert!(has(version, class_id), "class {class_id} {version}");
                assert!(tree(version, class_id).is_ok());
            }
        }
    }

    #[test]
    fn hashes_follow_the_editor() {
        let a = snapshot(Version::V2019, 43).map(|s| s.old_type_hash);
        let b = snapshot(Version::V2022, 43).map(|s| s.old_type_hash);
        assert!(a.is_some() && b.is_some() && a != b);
    }
}
