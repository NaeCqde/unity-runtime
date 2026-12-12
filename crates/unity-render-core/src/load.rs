//! The input dispatch and the per-format loaders.
//!
//! [`load_any`] looks at a path or a byte slice and picks the loader: a UnityFS bundle (`.bundle`,
//! `.assets`, `.vrca`, or any file whose first bytes are the UnityFS header), a `.unitypackage`
//! archive, a `.unity` scene, or a whole Unity project directory. Each loader fills a
//! [`crate::model::RenderScene`] and drops the input bytes behind it.

use std::path::Path;

use anyhow::{Context, Result};

use crate::model::RenderScene;

/// Load any supported Unity input into a render scene.
///
/// `path` is a file or a directory. The format is detected from the extension and, for files, from
/// the leading bytes, so a `.vrca`, a `.bundle` and a bare `.assets` all load the same way.
pub fn load_any(path: &Path) -> Result<RenderScene> {
    let _ = path;
    todo!("dispatch on the input and load it into a RenderScene")
}

/// Load a render scene from in-memory bytes, when the caller already holds the file.
pub fn load_bytes(name: &str, bytes: &[u8]) -> Result<RenderScene> {
    let _ = (name, bytes);
    todo!("load a RenderScene from bytes")
}