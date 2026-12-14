//! Restore a UnityFS bundle as an editable Unity project (`.unitypackage` plus `Assets/`).
//!
//! [`export`] plans the asset set ([`plan`]), then writes each asset:
//!
//! * one `.prefab` per root Transform: a document per GameObject and component, ids = the
//!   bundle path ids, intra-prefab references bare `{fileID: n}`;
//! * `.mat`, `.anim`, `.asset` (Mesh, Avatar, ScriptableObject), `.controller`, `.mask`:
//!   one document with Unity's fixed main object id (`2100000`, `7400000`, `4300000`, ...);
//! * `.png` per Texture2D (8-bit RGBA through `unity-asset-textures`) with a `TextureImporter`;
//! * `.ogg`/`.wav`/`.mp3`/`.aac` per AudioClip (the container its streamed data has, byte
//!   for byte) with an `AudioImporter`; `.fsb` is written too but Unity cannot import it;
//! * `.renderTexture` per RenderTexture, with a `NativeFormatImporter`;
//! * `<name>_<face>.png` (six, `+X -X +Y -Y +Z -Z`) plus `<name>.json` per Cubemap: Unity
//!   cannot import a Cubemap from images, so only the pixels and the face order survive;
//! * `Assets/<bundle>` and `Assets/<bundle>/<Class>` folder assets.
//!
//! Every `PPtr` becomes `{fileID, guid, type}` towards the asset the target landed in
//! ([`link`]); what cannot be wired is reported in the [`Report`], never dropped silently.
//! Pathnames are `Assets/<bundle name>/<Class>/<name or path id>.<ext>`; GUIDs are
//! `sha256(bundle name, class, path id)` shaped like v4 GUIDs; both are deterministic.

#[cfg(feature = "export")]
pub mod audio;
#[cfg(feature = "export")]
pub mod convert;
#[cfg(feature = "export")]
pub mod cubemap;
#[cfg(feature = "export")]
pub mod link;
pub mod map;
pub mod maps;
#[cfg(feature = "export")]
pub mod names;
#[cfg(feature = "export")]
pub mod plan;
#[cfg(feature = "export")]
pub mod prefab;
#[cfg(feature = "export")]
pub mod report;
#[cfg(feature = "export")]
pub mod shape;
#[cfg(feature = "export")]
pub mod texture;

pub use maps::{AssetRef, RefMap};

/// The restore itself ([`export`], [`Options`], [`Exported`]); needs the `export` feature.
#[cfg(feature = "export")]
mod restore;
#[cfg(feature = "export")]
pub use restore::{export, Exported, Options};
