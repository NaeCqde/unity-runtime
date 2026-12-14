//! The input of a command: a UnityFS bundle or a Unity project text asset.
//!
//! Decided once, here, by extension: `.unity .prefab .asset .mat .anim .controller .mask
//! .overrideController .physicMaterial .renderTexture .meta` are Unity's text form (read by
//! `unity-toolkit asset`), `.unity3d .bundle .vrca .bytes .ab` are UnityFS containers (read by
//! `unity-asset-io`). Any other extension is sniffed: text when the file starts with `%YAML`,
//! a bundle otherwise.

use crate::asset::error::CliError;
use anyhow::Result;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use unity_asset::TextAsset;
use unity_asset_io::Bundle;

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

/// The reader `--as` forces on every input, when it was given.
static FORCED: OnceLock<Kind> = OnceLock::new();

/// Force every input to be read as `kind` (from `--as`).
pub fn force(kind: Kind) {
    let _ = FORCED.set(kind);
}

/// Parse the value of `--as`.
pub fn parse_kind(name: &str) -> Result<Kind> {
    match name.to_ascii_lowercase().as_str() {
        "bundle" => Ok(Kind::Bundle),
        "text" => Ok(Kind::Text),
        other => Err(anyhow::Error::new(
            CliError::usage(format!("unknown --as value `{other}`"))
                .hint("pass --as bundle or --as text"),
        )),
    }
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
        /// How many bytes the input was (a pipe has no size to stat).
        size: u64,
    },
    /// A Unity project text asset.
    Text {
        /// The file it was read from.
        path: PathBuf,
        /// The parsed documents.
        asset: TextAsset,
        /// How many bytes the input was.
        size: u64,
    },
}

impl Input {
    /// Open `path` with the reader `--as` forces, its extension selects, or its content
    /// decides — in that order.
    ///
    /// The path is opened and read to EOF once, into memory: a named pipe, `/dev/fd/N`,
    /// `/dev/stdin` and `-` (standard input) are read the same way as a regular file, and
    /// nothing is ever stat-ed for a size, seek-ed or mmap-ed.
    ///
    /// The read runs on the runtime ([`tokio::fs::read`]) and the parse on the blocking pool;
    /// standard input (`-`) stays a synchronous read — the program owns it, see [`read_all`].
    pub async fn open_async(path: &Path) -> Result<Input> {
        let bytes = read_all_async(path).await?;
        let at = path.to_path_buf();
        let parsed = tokio::task::spawn_blocking(move || Input::from_bytes(&at, bytes));
        match parsed.await {
            Ok(result) => result,
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(e) => Err(anyhow::anyhow!("the parsing task was cancelled: {e}")),
        }
    }

    /// Decide what `bytes` are (the reader `--as` forces, the extension, the content), parse
    /// them, and remember `path` and the length that was read.
    fn from_bytes(path: &Path, bytes: Vec<u8>) -> Result<Input> {
        let size = bytes.len() as u64;
        let kind = FORCED
            .get()
            .copied()
            .filter(|k| *k != Kind::Sniff)
            .or_else(|| Some(kind(path)).filter(|k| *k != Kind::Sniff))
            .or_else(|| sniff(&bytes))
            .ok_or_else(|| ambiguous(path))?;
        match kind {
            Kind::Bundle => {
                let bundle = Bundle::from_vec(bytes).map_err(|e| {
                    CliError::input(format!("parsing bundle {}: {e:#}", display(path)))
                })?;
                Ok(Input::Bundle {
                    path: path.to_path_buf(),
                    bundle,
                    size,
                })
            }
            _ => {
                let text = std::str::from_utf8(&bytes).map_err(|e| {
                    CliError::input(format!("{} is not UTF-8 text: {e}", display(path)))
                        .hint("pass --as bundle if this is a UnityFS bundle")
                })?;
                let asset = TextAsset::from_text(text)
                    .map_err(|e| CliError::input(format!("parsing {}: {e:#}", display(path))))?;
                Ok(Input::Text {
                    path: path.to_path_buf(),
                    asset,
                    size,
                })
            }
        }
    }

    /// The file the input came from.
    pub fn path(&self) -> &Path {
        match self {
            Input::Bundle { path, .. } | Input::Text { path, .. } => path,
        }
    }

    /// How many bytes the input held (what was read, not what the path stats to).
    pub fn size(&self) -> u64 {
        match self {
            Input::Bundle { size, .. } | Input::Text { size, .. } => *size,
        }
    }

    /// The bundle, or the reason this input cannot answer a bundle-only question.
    pub fn bundle(&self) -> Result<&Bundle> {
        match self {
            Input::Bundle { bundle, .. } => Ok(bundle),
            Input::Text { .. } => Err(anyhow::Error::new(
                CliError::input(format!(
                    "{} is a Unity text asset: it has no blocks, type trees or object bytes \
                     (a text asset cannot answer this)",
                    self.path().display()
                ))
                .hint("pass the .unity3d/.vrca bundle instead"),
            )),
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
            Input::Text { path, asset, .. } => Ok((path, asset)),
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
    anyhow::Error::new(
        CliError::input(format!(
            "{} is a UnityFS bundle: it has no text documents, fields or field paths \
             (a bundle cannot answer this)",
            path.display()
        ))
        .hint("pass the .prefab/.asset/.unity text asset instead"),
    )
}

/// The file name of `path` (the whole path when it has none).
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// `path` as a message spells it (`-` is standard input).
fn display(path: &Path) -> String {
    if path.as_os_str() == "-" {
        "- (stdin)".to_owned()
    } else {
        path.display().to_string()
    }
}

/// Read `path` to EOF (standard input for `-`), exactly as [`Input::open_async`] does.
pub async fn bytes_async(path: &Path) -> Result<Vec<u8>> {
    read_all_async(path).await
}

/// Read `path` to EOF without blocking the runtime: standard input (`-`) is still read
/// synchronously — the program owns it, and a pipe to it is not a file the runtime can await.
async fn read_all_async(path: &Path) -> Result<Vec<u8>> {
    if path.as_os_str() == "-" {
        return read_all(path);
    }
    let read = tokio::fs::read(path).await.map_err(|e| {
        CliError::input(format!("reading {}: {e}", display(path)))
            .hint("the path must name a file, a FIFO, /dev/fd/N, /dev/stdin or `-`")
    })?;
    Ok(read)
}

/// Read `path` to EOF: standard input for `-`, the file otherwise, without any seek.
fn read_all(path: &Path) -> Result<Vec<u8>> {
    let mut reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(std::io::stdin().lock())
    } else {
        Box::new(std::fs::File::open(path).map_err(|e| {
            CliError::input(format!("reading {}: {e}", display(path)))
                .hint("the path must name a file, a FIFO, /dev/fd/N, /dev/stdin or `-`")
        })?)
    };
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|e| CliError::input(format!("reading {}: {e}", display(path))))?;
    Ok(bytes)
}

/// The reader the first bytes of `bytes` announce, when they announce one.
fn sniff(bytes: &[u8]) -> Option<Kind> {
    if bytes.starts_with(b"UnityFS\0") {
        Some(Kind::Bundle)
    } else if bytes.starts_with(b"%YAML") || bytes.starts_with(b"--- !u!") {
        Some(Kind::Text)
    } else {
        None
    }
}

/// The failure for content that is neither a bundle nor a Unity text asset.
fn ambiguous(path: &Path) -> anyhow::Error {
    anyhow::Error::new(
        CliError::input(format!(
            "{} is neither a UnityFS bundle nor a Unity text asset",
            display(path)
        ))
        .hint("pass --as bundle or --as text"),
    )
}
