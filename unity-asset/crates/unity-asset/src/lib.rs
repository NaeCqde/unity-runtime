//! Unity project **text assets**: `.unity`, `.prefab`, `.asset`, `.mat`, `.anim`,
//! `.controller`, `.mask`, `.overrideController`, `.physicMaterial`, `.renderTexture` and
//! importer `.meta` files.
//!
//! A text asset is Unity's YAML serialization of the same objects a bundle holds, so this
//! crate is the text counterpart of `unity-asset-io`: it reads the file into an ordered list of
//! [`TextDocument`]s (class id, file id, class name, typed [`Val`] field tree) and writes
//! them back.
//!
//! ```
//! # fn main() -> anyhow::Result<()> {
//! let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Cube\n";
//! let asset = unity_asset::TextAsset::from_text(text)?;
//! assert_eq!(asset.documents()[0].type_name(), "GameObject");
//! assert_eq!(asset.to_text(), text);
//! # Ok(())
//! # }
//! ```
//!
//! # The dialect handled here
//!
//! * The `%YAML 1.1` / `%TAG !u! tag:unity3d.com,2011:` header and the
//!   `--- !u!<class> &<file id>` document markers.
//! * `stripped` markers (prefab-instance placeholder objects).
//! * The document order Unity writes: the file is kept as an ordered list, never sorted.
//! * Importer `.meta` files: plain YAML without documents. They are kept verbatim
//!   ([`TextAsset::is_plain`]); they carry no objects, and writing them back is identity.
//! * Text cannot say what the field tree says: `1` is `bool` or `int`, `1.0` is `f32` or
//!   `f64`, an all-zero string is a byte blob or a string, and `m_TagString: Player` replaces
//!   the runtime `m_Tag: 5` index. What the text *does* say is a reference: `{fileID: 5}` and
//!   `{fileID: 5, guid: …, type: 3}` both read as one reference value. A field
//!   tree edited in place is therefore written with the spelling of the text it came from
//!   ([`spelling`] keeps the lexemes of unchanged values, their flow or block layout and
//!   their number text), and only a *changed* value can be spelled differently:
//!   [`TextAsset::losses`] reports those.
//!
//! # Round trip
//!
//! `text -> TextAsset -> text` is byte-identical for every Unity-written file, because each
//! document keeps the chunk of text it came from and an untouched document echoes it.
//! [`TextAsset::fidelity`] is that gate (every fixture in `tests/data` asserts it), and
//! [`TextAsset::emitter_fidelity`] checks the stricter promise: writing the parsed nodes
//! reproduces the original text too, so an *edited* document differs from it only on the
//! lines the edit touched. A document edited through [`TextDocument::val_mut`] is written
//! from its field tree with the original spelling kept ([`spelling`]) — the edit is the only
//! line that can change.

mod asset;
#[cfg(feature = "async")]
mod asset_async;
pub mod diff;
mod document;
mod fidelity;
mod kind;
mod path;
mod scene;
pub mod spelling;
mod splice;
mod split;

pub use asset::TextAsset;
pub use document::{write_document, TextDocument};
pub use fidelity::{Difference, Fidelity, Loss};
pub use kind::Kind;
pub use path::{lookup, lookup_mut, node_get, node_set, paths_of, FieldPath, LookupError, Step};
pub use scene::{scene_val, tag_index, SceneObject};
pub use splice::Spliced;
pub use split::{split, Split};
