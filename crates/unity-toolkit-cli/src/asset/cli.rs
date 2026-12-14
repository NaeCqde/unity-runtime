//! The command line surface: one variant per subcommand, parsed by `clap`.

use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args, Debug)]
#[command(about = "Inspect, dump and extract Unity bundles and project text assets")]
pub struct Cli {
    /// Print exactly one JSON document on stdout (data only; humans read stderr).
    ///
    /// Global: it may come before or after the subcommand.
    #[arg(long, global = true)]
    pub json: bool,
    /// Treat every input as a bundle or as a Unity text asset (instead of sniffing it).
    ///
    /// Global, for inputs a name cannot classify: stdin, a FIFO, or a file without an
    /// extension.
    #[arg(long, alias = "as", global = true, value_name = "bundle|text")]
    pub as_kind: Option<String>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Nodes, SerializedFile count, Unity version and the class inventory of bundles.
    Info {
        /// One or more UnityFS bundles.
        #[arg(required = true)]
        bundles: Vec<PathBuf>,
        /// Parse every object and fail on any parse error, trailing byte or layout issue.
        #[arg(long)]
        strict: bool,
    },
    /// List objects: file, path id, class and (when cheaply reachable) name.
    Ls {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Only this class (id or name, e.g. `28` or `Texture2D`).
        #[arg(long)]
        class: Option<String>,
        /// Stop after N objects.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Print the type tree of a class.
    Tree {
        /// The bundle.
        bundle: PathBuf,
        /// Class id or name.
        #[arg(long)]
        class: String,
        /// Which type-table entry of that class (MonoBehaviour has one per script).
        #[arg(long, default_value_t = 0)]
        index: usize,
    },
    /// Print the field tree of one object (the first of the class unless --path-id).
    Peek {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Class id or name.
        #[arg(long)]
        class: String,
        /// A specific object.
        #[arg(long)]
        path_id: Option<i64>,
        /// Levels of nesting to expand; deeper values are summarised.
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// Fail when the type tree leaves trailing bytes.
        #[arg(long)]
        strict: bool,
    },
    /// Texture2D histogram over width, height, format and mip count (always JSON).
    Formats {
        /// The bundle.
        bundle: PathBuf,
    },
    /// Write one `objects.json` per class under --out.
    Objects {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Output directory (default: `output`).
        #[arg(long, default_value = "output")]
        out: PathBuf,
        /// Only this class (id or name).
        #[arg(long)]
        class: Option<String>,
        /// Elide byte blobs longer than this.
        #[arg(long, default_value_t = 64)]
        max_bytes: usize,
        /// Elide arrays longer than this.
        #[arg(long, default_value_t = 4096)]
        max_array: usize,
        /// Fail on trailing bytes or layout issues too (parse errors always fail).
        #[arg(long)]
        strict: bool,
    },
    /// Write every SerializedFile node and loose resource node plus a manifest.
    Extract {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory (default: `output`).
        #[arg(long, default_value = "output")]
        out: PathBuf,
        /// Fail on any layout issue in the extracted SerializedFiles.
        #[arg(long)]
        strict: bool,
    },
    /// Restore a bundle as a `.unitypackage` (and, with `--assets-dir`, as a project tree).
    ///
    /// Shader and script names are resolved through the tables shipped with `unity-asset-restore`;
    /// `--shader-map` and `--script-map` layer more on top.
    Package {
        /// The bundle.
        bundle: PathBuf,
        /// The `.unitypackage` to write (default: `output.unitypackage`).
        #[arg(long, default_value = "output.unitypackage")]
        out: PathBuf,
        /// Also write the project tree: `<dir>/Assets/...` with the `.meta` files
        /// (default when given without a value: `output`).
        #[arg(long, num_args = 0..=1, default_missing_value = "output")]
        assets_dir: Option<PathBuf>,
        /// Extra shader map (JSON: name → {guid, fileID}), merged into the shipped table
        /// (a name both spell takes the GUID from this file).
        #[arg(long)]
        shader_map: Option<PathBuf>,
        /// Extra script map (JSON: type name → {guid, fileID}), merged into the shipped
        /// table (a name both spell takes the GUID from this file).
        #[arg(long)]
        script_map: Option<PathBuf>,
        /// Export objects that would otherwise be rejected as raw Unity YAML `.asset` files
        /// (and keep unknown-class components inside prefabs) instead of dropping them.
        #[arg(long)]
        keep_rejected: bool,
    },
    /// Build `shader-map.json` and `script-map.json` from a project's `Assets` folder, a
    /// `.unitypackage`, or a `.zip`.
    Map {
        /// Folders (a project's `Assets` as the editor sees it), `.unitypackage` or `.zip`.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Where the maps are written (default: `output`). `--out data`
        /// regenerates the tables shipped with this repository.
        #[arg(long, default_value = "output")]
        out: PathBuf,
        /// An existing shader map merged over what was scanned (its GUIDs win).
        #[arg(long)]
        shader_map: Option<PathBuf>,
        /// An existing script map merged over what was scanned (its GUIDs win).
        #[arg(long)]
        script_map: Option<PathBuf>,
    },
    /// Repack a bundle (`bundle write`) and check a repack (`bundle roundtrip`).
    #[command(name = "bundle")]
    Bundle {
        #[command(subcommand)]
        cmd: BundleCmd,
    },
    /// Write a bundle without the objects of the given classes.
    ///
    /// The objects that referenced the stripped ones keep their bytes and their references,
    /// which are now dangling; the strip reports that they are lost instead of fixing them.
    Strip(StripArgs),
    /// Convert a bundle to another Unity version (`retarget`), or report mismatches
    /// (`retarget check`).
    ///
    /// Converting never modifies the input: the result always goes to a new path, and an
    /// output that already exists is only overwritten with `--force`.
    #[command(
        args_conflicts_with_subcommands = true,
        subcommand_precedence_over_arg = true
    )]
    Retarget {
        #[command(flatten)]
        convert: RetargetConvertArgs,
        #[command(subcommand)]
        action: Option<RetargetAction>,
    },
    /// Typed GameObject hierarchy: local TRS, world position, components, depth histogram.
    Scene {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
    },
    /// Decode every Texture2D (streamed and Crunch included) to PNG plus a manifest.
    Textures {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory (default: `output`).
        #[arg(long, default_value = "output")]
        out: PathBuf,
    },
    /// Write every mesh as neutral JSON (and optionally OBJ/MTL) plus a channel report.
    Meshes {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory (default: `output`).
        #[arg(long, default_value = "output")]
        out: PathBuf,
        /// Also write `.obj` / `.mtl` files.
        #[arg(long)]
        obj: bool,
    },
    /// Materials with shader, typed properties and resolved texture files.
    Materials {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
    },
    /// AnimationClips: bindings, classes and curve stores.
    Anims {
        /// The bundle.
        bundle: PathBuf,
    },
    /// Write every object as a Unity YAML document (`yaml`), or inspect one (`yaml parse`).
    ///
    /// `yaml` writes `<ClassId>_<pathId>.asset` plus a manifest under `--out`; `yaml parse`
    /// reads one text asset and lists or dumps its documents.
    #[command(
        args_conflicts_with_subcommands = true,
        subcommand_precedence_over_arg = true
    )]
    Yaml {
        #[command(flatten)]
        write: YamlWriteArgs,
        #[command(subcommand)]
        action: Option<YamlAction>,
    },
    /// Print one field of one text document and the kind of value it holds.
    Get {
        /// The bundle or Unity project text asset (decided by extension).
        file: PathBuf,
        /// The document's path id (the `&<id>` of its marker).
        #[arg(long)]
        path_id: Option<i64>,
        /// The document's class, when the path id alone does not decide.
        #[arg(long)]
        class: Option<String>,
        /// The field path, e.g. `m_Name`, `m_Children.2`, `m_Floats`.
        #[arg(long)]
        field: String,
    },
    /// List the field paths of a text document (what can be read and set).
    Paths {
        /// The bundle or Unity project text asset (decided by extension).
        file: PathBuf,
        /// One document; every document when omitted.
        #[arg(long)]
        path_id: Option<i64>,
        /// Only documents of this class (id or name).
        #[arg(long)]
        class: Option<String>,
        /// Stop descending after this many steps.
        #[arg(long)]
        max_depth: Option<usize>,
    },
    /// Replace one field of one text document and write the file back.
    ///
    /// Only the edited document is re-emitted; every other document of the file is
    /// written back byte for byte as it was read.
    Set {
        /// The bundle or Unity project text asset (decided by extension).
        file: PathBuf,
        /// The document's path id (the `&<id>` of its marker).
        #[arg(long)]
        path_id: Option<i64>,
        /// The document's class, when the path id alone does not decide.
        #[arg(long)]
        class: Option<String>,
        /// The field path to replace.
        #[arg(long)]
        field: String,
        /// The new value, as text (a flow literal for a struct or an array).
        #[arg(long)]
        value: String,
        /// How to read the value: auto (keep the field's kind), int, float, string, bool.
        #[arg(long, default_value = "auto")]
        kind: String,
        /// Write the result to a new file.
        #[arg(long, conflicts_with = "in_place")]
        out: Option<PathBuf>,
        /// Write the result over the input file.
        #[arg(long)]
        in_place: bool,
        /// Overwrite an existing --out file.
        #[arg(long)]
        force: bool,
    },
    /// Compare two assets document by document and report what differs (exit 1 when they do).
    ///
    /// Documents are paired by `(path id, class)` and their fields are compared as values, not
    /// as text: two spellings of one value (`{fileID: 1}` and `{m_FileID: 0, m_PathID: 1}`,
    /// `0` and `-0`, `1` and `true`) are equal. Both sides must be text assets or both bundles.
    Diff {
        /// The old asset (a text asset or a bundle).
        a: PathBuf,
        /// The new asset, of the same kind as `a`.
        b: PathBuf,
        /// Report additions only.
        #[arg(long, conflicts_with_all = ["only_removed", "only_changed"])]
        only_added: bool,
        /// Report removals only.
        #[arg(long, conflicts_with_all = ["only_added", "only_changed"])]
        only_removed: bool,
        /// Report changed fields only.
        #[arg(long, conflicts_with_all = ["only_added", "only_removed"])]
        only_changed: bool,
        /// Truncate every reported list to N entries.
        #[arg(long)]
        max_items: Option<usize>,
        /// Compare only the documents with this path id.
        #[arg(long)]
        path_id: Option<i64>,
        /// Compare only the documents of this class (id or name).
        #[arg(long)]
        class: Option<String>,
    },
}

/// `unity-toolkit asset bundle <verb>`: the bundle writer and its check.
#[derive(Subcommand, Debug)]
pub enum BundleCmd {
    /// Repack a bundle (read, re-serialize, recompress) and print the node table and hashes.
    Write(BundleWriteArgs),
    /// Read, write and read again; report per-node and per-object equality (exit 1 on a
    /// difference).
    Roundtrip(BundleRoundtripArgs),
    /// Delete objects from a bundle, nulling every reference to them.
    Delete(BundleDeleteArgs),
}

/// The arguments of `unity-toolkit asset bundle delete`.
#[derive(Args, Debug)]
pub struct BundleDeleteArgs {
    /// The input bundle.
    pub input: PathBuf,
    /// Path id to delete; repeat for more than one.
    #[arg(long = "path-id", value_name = "ID", required = true)]
    pub path_id: Vec<i64>,
    /// SerializedFile to delete from (0 is the first).
    #[arg(long, value_name = "INDEX")]
    pub file: Option<usize>,
    /// What a reference to a deleted object becomes: `FILE_ID,PATH_ID` (default: `0,0`).
    #[arg(long, value_name = "FILE_ID,PATH_ID")]
    pub replace: Option<String>,
    /// The bundle to write (default: `output.unity3d`).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
    /// Block compression: none, lz4 or lzma.
    #[arg(long, default_value = "lz4")]
    pub compression: String,
}

/// The arguments of `unity-toolkit asset strip`.
#[derive(Args, Debug)]
pub struct StripArgs {
    /// The input bundle.
    pub input: PathBuf,
    /// The bundle to write.
    pub output: PathBuf,
    /// Class to strip (id or name, e.g. `48` or `Shader`); repeat for more than one.
    #[arg(long = "class", value_name = "NAME|ID")]
    pub class: Vec<String>,
    /// Keep only the first N objects of every file and drop the rest. Use with `--class` to
    /// narrow a search: half the bundle at a time, which is how a cause that is not one class
    /// is found.
    #[arg(long = "keep-first", value_name = "N")]
    pub keep_first: Option<usize>,
}

/// The arguments of `unity-toolkit asset bundle write`.
#[derive(Args, Debug)]
pub struct BundleWriteArgs {
    /// The input bundle.
    pub input: PathBuf,
    /// The bundle to write.
    pub output: PathBuf,
    /// Block compression: none, lz4 or lzma.
    #[arg(long, default_value = "lz4")]
    pub compression: String,
    /// LZMA preset, 0 (fastest, largest) to 9 (slowest, smallest).
    #[arg(long)]
    pub preset: Option<u32>,
    /// Uncompressed bytes per storage block; 0 stores the whole stream as one block.
    #[arg(long, value_name = "BYTES")]
    pub block_size: Option<usize>,
}

/// The arguments of `unity-toolkit asset bundle roundtrip`.
#[derive(Args, Debug)]
pub struct BundleRoundtripArgs {
    /// The bundle.
    pub input: PathBuf,
    /// Block compression of the rewritten bundle: none, lz4 or lzma.
    #[arg(long, default_value = "lz4")]
    pub compression: String,
}

/// `unity-toolkit asset retarget <verb>`.
#[derive(Subcommand, Debug)]
pub enum RetargetAction {
    /// Report every object, serializedVersion and container header that does not match a
    /// Unity version, without converting (read only).
    Check(RetargetCheckArgs),
}

/// The arguments of `unity-toolkit asset retarget check`.
#[derive(Args, Debug)]
pub struct RetargetCheckArgs {
    /// The bundle to inspect.
    pub bundle: PathBuf,
    /// Version the bundle must match: 2019.4, 2022.3 or 6000.0.
    #[arg(long)]
    pub at: String,
}

/// The arguments of `unity-toolkit asset retarget` (the conversion); all required, checked in `main`.
///
/// They are optional here only so that `unity-toolkit asset retarget check` can take the same base command.
#[derive(Args, Debug, Default)]
pub struct RetargetConvertArgs {
    /// The source bundle (read only).
    pub input: Option<PathBuf>,
    /// The converted bundle to write.
    pub output: Option<PathBuf>,
    /// Target version: 2019.4, 2022.3 or 6000.0 (adjacent steps only).
    #[arg(long)]
    pub to: Option<String>,
    /// Overwrite an existing output file.
    #[arg(long)]
    pub force: bool,
    /// Also write the drop report as Markdown to this path.
    #[arg(long)]
    pub report: Option<PathBuf>,
}

/// `unity-toolkit asset yaml <verb>`.
#[derive(Subcommand, Debug)]
pub enum YamlAction {
    /// Parse a Unity text asset (.asset/.prefab/.anim/...) and list or dump its documents.
    Parse(YamlParseArgs),
}

/// The arguments of `unity-toolkit asset yaml parse`.
#[derive(Args, Debug)]
pub struct YamlParseArgs {
    /// The YAML asset.
    pub file: PathBuf,
}

/// The arguments of `unity-toolkit asset yaml` (the document writer); `bundle` and `--out` are required and
/// checked in `main`, so that `unity-toolkit asset yaml parse` can share the base command.
#[derive(Args, Debug, Default)]
pub struct YamlWriteArgs {
    /// The bundle or Unity project text asset (decided by extension).
    pub bundle: Option<PathBuf>,
    /// Output directory.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Re-parse every written file and report byte-identical status.
    #[arg(long)]
    pub check: bool,
}

impl RetargetConvertArgs {
    /// The required parts of a conversion, or the usage error that names what is missing.
    pub fn parts(&self) -> anyhow::Result<(PathBuf, PathBuf, String)> {
        match (&self.input, &self.output, &self.to) {
            (Some(input), Some(output), Some(to)) => {
                Ok((input.clone(), output.clone(), to.clone()))
            }
            _ => Err(crate::asset::error::missing_arguments(
                "unity-asset retarget <input> <output> --to 2019.4|2022.3|6000.0",
            )),
        }
    }
}

impl YamlWriteArgs {
    /// The required parts of a document dump, or the usage error that names what is missing.
    pub fn parts(&self) -> anyhow::Result<(PathBuf, PathBuf)> {
        match (&self.bundle, &self.out) {
            (Some(bundle), Some(out)) => Ok((bundle.clone(), out.clone())),
            _ => Err(crate::asset::error::missing_arguments(
                "unity-asset yaml <bundle> --out <dir>",
            )),
        }
    }
}
