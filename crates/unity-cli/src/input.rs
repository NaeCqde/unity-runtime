//! The input of a command: a UnityFS bundle or a Unity project text asset.
//!
//! Decided once, here, by extension: `.unity .prefab .asset .mat .anim .controller .mask
//! .overrideController .physicMaterial .renderTexture .meta` are Unity's text form (read by
//! `unity-asset`), `.unity3d .bundle .vrca .bytes .ab` are UnityFS containers (read by
//! `unity-io`). Any other extension is sniffed: text when the file starts with `%YAML`,
//! a bundle otherwise.

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};
use unity_asset::TextAsset;
use unity_io::Bundle;

/// Unity project asset extensions written as YAML text.
const TEXT_EXTENSIONS: [&str; 11] = [
    "unity",
    "prefab",
    "asset",
    "mat",
    "anim",
    "controller",
    "mask",
    "overridecontroller",
    "physicmaterial",
    "rendertexture",
    "meta",
];

/// UnityFS container extensions.
const BUNDLE_EXTENSIONS: [&str; 5] = ["unity3d", "bundle", "vrca", "bytes", "ab"];

/// Which reader a path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A UnityFS bundle.
    Bundle,
    /// A Unity project text asset.
    Text,
    /// Decide by content.
    Sniff,
}

/// The reader a file name selects, by extension only.
pub fn kind(path: &Path) -> Kind {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return Kind::Sniff;
    };
    let ext = ext.to_ascii_lowercase();
    if TEXT_EXTENSIONS.contains(&ext.as_str()) {
        Kind::Text
    } else if BUNDLE_EXTENSIONS.contains(&ext.as_str()) {
        Kind::Bundle
    } else {
        Kind::Sniff
    }
}

/// One command input, opened.
pub enum Input {
    /// A UnityFS bundle.
    Bundle {
        /// The file it was read from.
        path: PathBuf,
        /// The opened container.
        bundle: Bundle,
    },
    /// A Unity project text asset.
    Text {
        /// The file it was read from.
        path: PathBuf,
        /// The parsed documents.
        asset: TextAsset,
    },
}

impl Input {
    /// Open `path` with the reader its extension (or content) selects.
    pub fn open(path: &Path) -> Result<Input> {
        match kind(path) {
            Kind::Text => Input::text(path),
            Kind::Bundle => Ok(Input::Bundle {
                path: path.to_path_buf(),
                bundle: Bundle::open(path)?,
            }),
            Kind::Sniff => {
                let head = read_head(path)?;
                if head.iter().copied().eq(b"%YAML".iter().copied()) {
                    Input::text(path)
                } else {
                    Ok(Input::Bundle {
                        path: path.to_path_buf(),
                        bundle: Bundle::open(path)?,
                    })
                }
            }
        }
    }

    fn text(path: &Path) -> Result<Input> {
        // Read to EOF (`read_to_string`), never stat-and-seek: a non-regular input — a FIFO,
        // `/dev/fd/N`, `/dev/stdin` — has no length to check and no offset to return to.
        Ok(Input::Text {
            path: path.to_path_buf(),
            asset: TextAsset::read(path)?,
        })
    }

    /// The file the input came from.
    pub fn path(&self) -> &Path {
        match self {
            Input::Bundle { path, .. } | Input::Text { path, .. } => path,
        }
    }

    /// The bundle, or the reason this input cannot answer a bundle-only question.
    pub fn bundle(&self) -> Result<&Bundle> {
        match self {
            Input::Bundle { bundle, .. } => Ok(bundle),
            Input::Text { .. } => bail!(
                "{} is a Unity text asset: it has no blocks, type trees or object bytes \
                 (a text asset cannot answer this); pass the .unity3d/.vrca bundle instead",
                self.path().display()
            ),
        }
    }

    /// The class ids this input actually holds, for `--class` name lookups a text asset
    /// cannot answer from a type tree.
    pub fn class_names(&self) -> Vec<(i32, String)> {
        match self {
            Input::Bundle { bundle, .. } => bundle
                .files()
                .iter()
                .flat_map(|f| {
                    f.types().iter().map(|t| {
                        (
                            t.class_id,
                            t.tree
                                .as_ref()
                                .map_or_else(String::new, |x| x.type_name().to_owned()),
                        )
                    })
                })
                .collect(),
            Input::Text { asset, .. } => asset
                .documents()
                .iter()
                .map(|d| (d.class_id(), d.type_name().to_owned()))
                .collect(),
        }
    }

    /// The text asset, or the reason this input cannot answer a text-only question.
    pub fn asset(&self) -> Result<&TextAsset> {
        match self {
            Input::Text { asset, .. } => Ok(asset),
            Input::Bundle { .. } => Err(bundle_refusal(self.path())),
        }
    }

    /// The text asset, owned, for a command that writes it back.
    pub fn into_asset(self) -> Result<(PathBuf, TextAsset)> {
        match self {
            Input::Text { path, asset } => Ok((path, asset)),
            Input::Bundle { path, .. } => Err(bundle_refusal(&path)),
        }
    }

    /// The input's file name (`node_name` for a bundle stays available through [`Input::bundle`]).
    pub fn file_name(&self) -> String {
        file_name(self.path())
    }
}

/// Why a bundle cannot answer a text-only question (the mirror of [`Input::bundle`]).
fn bundle_refusal(path: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "{} is a UnityFS bundle: it has no text documents, fields or field paths \
         (a bundle cannot answer this); pass the .prefab/.asset/.unity text asset instead",
        path.display()
    )
}

/// The file name of `path` (the whole path when it has none).
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn read_head(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut head = vec![0u8; 5];
    let mut read = 0;
    while read < head.len() {
        match file.read(&mut head[read..])? {
            0 => break,
            n => read += n,
        }
    }
    head.truncate(read);
    Ok(head)
}
