//! `unity-asset-io`: a generic, type-tree driven reader for Unity asset bundles.
//!
//! The crate reads UnityFS containers ([`Bundle`]), the SerializedFiles inside them
//! ([`SerializedFile`]) and decodes any object into a neutral value tree ([`Val`]) by
//! walking the type tree the bundle itself carries. Nothing about a class layout is
//! hardcoded: only Unity's on-disk primitives and the field names of the tree are used.
//!
//! ```no_run
//! # fn main() -> anyhow::Result<()> {
//! let bundle = unity_asset_io::Bundle::open("avatar.vrca")?;
//! for file in bundle.files() {
//!     for obj in file.objects().iter().filter(|o| o.class_id == 28) {
//!         let texture = file.read_object(obj)?;
//!         println!("{:?}", texture.get("m_Name"));
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! With the default `async` feature every file entry point has an `_async` twin
//! ([`Bundle::open_async`], [`Bundle::write_async`], [`Bundle::edit_path_async`]) that reads
//! and writes without blocking the calling task; the blocking ones are kept as they were.

pub mod bundle;
#[cfg(feature = "async")]
mod bundle_async;
pub mod bundle_delete;
pub mod bundle_edit;
pub mod bundle_low;
pub mod bundle_table;
pub mod bundle_write;
pub mod class_ids;
pub mod common_strings;
pub mod compression;
pub mod json;
pub mod lzma;
pub mod reader;
pub mod serialized;
pub mod sha256;
pub mod stype;
pub mod typetree;
pub mod typetree_read;
pub mod typetree_write;
pub mod value;
pub mod version;
pub mod writer;

pub use bundle::{BlockInfo, Bundle, BundleHeader, BundleNode};
pub use bundle_edit::{Change, Edit};
pub use bundle_table::WriteReport;
pub use bundle_write::{StoredTable, WriteOptions};
pub use compression::Compression;
pub use lzma::LzmaSettings;
pub use reader::Reader;
pub use serialized::{
    External, Object, ObjectEdit, ObjectEntry, ObjectMut, ObjectRead, SerializedFile,
};
pub use stype::SerializedType;
pub use typetree::{Node, TypeTree};
pub use value::Val;
pub use writer::Writer;
