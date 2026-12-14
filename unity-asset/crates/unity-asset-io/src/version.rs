//! Where Unity's format versions change, in one place.
//!
//! Everything that branches on a format version compares against the constants below, so the
//! set of versions this crate understands can be read (and extended) without grepping.
//!
//! # SerializedFile (`m_FormatVersion`)
//!
//! | version | Unity | what changes |
//! |---|---|---|
//! | 21 | 2019.4 | `typeDependencies` / reference-type table, `i32` object offsets |
//! | 22 | 2020.1 – 2022.3 | 48-byte header, `i64` object offsets |
//! | 23 | Unity 6 (newer 6.x) | the type-tree payload is wrapped: `Hash128 contentHash`, `u32 size`, then `"mhtt"`, `i32 blobVersion`, the node blob, `u32 refHashCount`, that many 16-byte hashes |
//! | 26 | Unity 6 (newer 6.x) | after the reference-type table, a shared-subtree table: `i32 count`, then entries shaped like a version-23 payload |
//!
//! Sources (primary for the layout: a reimplementation reading real Unity 6 files):
//! - UnityPy, commit `d307307b7a` (2026-10-05), `UnityPy/files/SerializedFile.py` and
//!   `UnityPy/helpers/TypeTreeNode.py`:
//!   <https://github.com/K0lb3/UnityPy/commit/d307307b7a>
//! - the earlier version-23 commit (2026-09-30) that introduced `type_tree_content_hash` /
//!   `type_tree_serialized_size`, i.e. the same `Hash128` + `u32` prefix:
//!   <https://github.com/K0lb3/UnityPy/commits/master/UnityPy/files/SerializedFile.py>
//!
//! The `"mhtt"` magic and the `u32` sizes are what UnityPy validates; Unity itself does not
//! document the format, so these are the constants the reader trusts.
//!
//! # Bundle (`UnityFS` version)
//!
//! | version | Unity | what changes |
//! |---|---|---|
//! | 6 | 5.x | block table without the `i64` size field, blocks read sequentially |
//! | 7 | 2019.4 | 16-byte alignment after the header, `i64` bundle size |
//! | 8 | 2022.2 – 2022.3 | `FLAG_DATA_PADDED` (`0x200`), otherwise as 7 |
//! | 9 | Unity 6 (newer 6.x) | each block-table entry gains a `u64` absolute offset and blocks are read by seeking to it instead of sequentially |
//!
//! Source for 8 and 9 (UnityPy `BundleFile.py` + `CompressionHelper.BlockInfo.from_reader`,
//! same commit as above):
//! - <https://github.com/K0lb3/UnityPy/blob/master/UnityPy/helpers/CompressionHelper.py>
//! - <https://github.com/K0lb3/UnityPy/blob/master/UnityPy/files/BundleFile.py>

/// SerializedFile version from which the type-tree payload is a `Hash128` + `u32` sized blob.
pub const TYPETREE_HASHED: i32 = 23;

/// SerializedFile version from which a shared-subtree table follows the reference types.
pub const SHARED_SUBTREES: i32 = 26;

/// Bundle version from which block-table entries carry their own `u64` offset.
pub const BLOCK_OFFSETS: u32 = 9;

/// Magic at the start of a version-23+ type-tree payload (`"mhtt"`).
pub const TYPETREE_MAGIC: [u8; 4] = *b"mhtt";

/// The editor version this crate was brought up to date against (Unity 6 LTS).
pub const UNITY_6_LTS: &str = "6000.0.67f1";

/// `true` when `unity_version` (`"6000.0.67f1"`, `"6000.0"`) is a Unity 6 engine version.
pub fn is_unity_6(unity_version: &str) -> bool {
    unity_version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 6000)
}
