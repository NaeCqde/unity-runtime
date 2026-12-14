//! Reading and writing Unity `.unitypackage` archives.
//!
//! A package is a gzipped ustar archive with one directory per asset GUID:
//!
//! ```text
//! <guid>/asset         the asset bytes (missing for folders)
//! <guid>/asset.meta    the importer block, see [`Meta`]
//! <guid>/pathname      Assets/<folder>/<name>.<ext>
//! <guid>/preview.png   optional
//! ```
//!
//! [`Package`] holds the assets keyed by [`Guid`]; the archive it writes is a pure function
//! of its content (entries ordered by GUID, one fixed mtime, uid/gid 0, deterministic
//! compression), so repeated runs are byte-identical. No external `tar`/`gzip` is run.
//!
//! Reading accepts gzipped and plain tar input and never panics on a damaged package: what
//! can be recovered is recovered and reported by [`Package::problems`].
//!
//! ```
//! use unity_asset_package::{AssetEntry, Guid, Meta, Package};
//! let guid = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();
//! let mut p = Package::new();
//! p.add_asset(guid, AssetEntry {
//!     asset_bytes: Some(b"%YAML 1.1\n".to_vec()),
//!     meta: Meta::prefab(&guid),
//!     pathname: "Assets/X/a.prefab".into(),
//!     preview: None,
//! }).unwrap();
//! let back = Package::from_bytes(&p.to_bytes().unwrap()).unwrap();
//! assert_eq!(back.get(&guid), p.get(&guid));
//! ```
//!
//! With the default `async` feature the file entry points have `_async` twins
//! ([`Package::read_async`], [`Package::from_dir_async`], [`Package::write_async`],
//! [`Package::unpack_async`]); the blocking ones are kept as they were.

mod guid;
mod merge;
mod meta;
mod package;
#[cfg(feature = "async")]
mod package_async;
mod read;
mod tar;
mod validate;

pub use guid::Guid;
pub use merge::{MergeConflict, MergeReport};
pub use meta::{Importer, Meta, TextureImport};
pub use package::{AssetEntry, Package, DEFAULT_MTIME};
