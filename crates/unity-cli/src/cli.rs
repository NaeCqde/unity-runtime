//! The command line surface: one variant per subcommand, parsed by `clap`.

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "unity",
    version,
    about = "Inspect, dump and extract Unity bundles and project text assets"
)]
pub struct Cli {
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
        /// Fail when the type tree leaves trailing bytes.
        #[arg(long)]
        strict: bool,
    },
    /// Texture2D histogram over width, height, format and mip count (always JSON).
    Formats {
        /// The bundle.
        bundle: PathBuf,
        /// Accepted for symmetry; the output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write one `objects.json` per class under --out.
    Objects {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Output directory.
        #[arg(long)]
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
        /// Print one JSON summary document.
        #[arg(long)]
        json: bool,
        /// Fail on trailing bytes or layout issues too (parse errors always fail).
        #[arg(long)]
        strict: bool,
    },
    /// Write every SerializedFile node and loose resource node plus a manifest.
    Extract {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory.
        #[arg(long)]
        out: PathBuf,
        /// Print one JSON summary document.
        #[arg(long)]
        json: bool,
        /// Fail on any layout issue in the extracted SerializedFiles.
        #[arg(long)]
        strict: bool,
    },
    /// Repack a bundle (read, re-serialize, recompress) and print the node table and hashes.
    BundleWrite {
        /// The input bundle.
        input: PathBuf,
        /// The bundle to write.
        output: PathBuf,
        /// Block compression: none, lz4 or lzma.
        #[arg(long, default_value = "lz4")]
        compression: String,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Convert a bundle to another Unity version (2019.4 <-> 2022.3) and report what was lost.
    ///
    /// The input file is never modified: the result always goes to a new path, and an
    /// output that already exists is only overwritten with `--force`.
    Retarget {
        /// The source bundle (read only).
        input: PathBuf,
        /// The converted bundle to write.
        output: PathBuf,
        /// Target version: 2019.4 or 2022.3.
        #[arg(long)]
        to: String,
        /// Overwrite an existing output file.
        #[arg(long)]
        force: bool,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
        /// Also write the drop report as Markdown to this path.
        #[arg(long)]
        report: Option<PathBuf>,
    },
    /// Report every object, serializedVersion and container header that does not match a
    /// Unity version, without converting (read only).
    RetargetCheck {
        /// The bundle to inspect.
        bundle: PathBuf,
        /// Version the bundle must match: 2019.4 or 2022.3.
        #[arg(long)]
        at: String,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Read, write and read again; report per-node and per-object equality (exit 1 on a difference).
    BundleRoundtrip {
        /// The bundle.
        input: PathBuf,
        /// Block compression of the rewritten bundle: none, lz4 or lzma.
        #[arg(long, default_value = "lz4")]
        compression: String,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Typed GameObject hierarchy: local TRS, world position, components, depth histogram.
    Scene {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Decode every Texture2D (streamed and Crunch included) to PNG plus a manifest.
    Textures {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory.
        #[arg(long)]
        out: PathBuf,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Write every mesh as neutral JSON (and optionally OBJ/MTL) plus a channel report.
    Meshes {
        /// The bundle.
        bundle: PathBuf,
        /// Output directory.
        #[arg(long)]
        out: PathBuf,
        /// Also write `.obj` / `.mtl` files.
        #[arg(long)]
        obj: bool,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Materials with shader, typed properties and resolved texture files.
    Materials {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// AnimationClips: bindings, classes and curve stores.
    Anims {
        /// The bundle.
        bundle: PathBuf,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
    },
    /// Write every object as a Unity YAML document (`<ClassId>_<pathId>.asset`) plus a manifest.
    Yaml {
        /// The bundle or Unity project text asset (decided by extension).
        bundle: PathBuf,
        /// Output directory.
        #[arg(long)]
        out: PathBuf,
        /// Re-parse every written file and report byte-identical status.
        #[arg(long)]
        check: bool,
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
        /// Print one JSON document.
        #[arg(long)]
        json: bool,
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
    /// Parse a Unity text asset (.asset/.prefab/.anim/...) and list or dump its documents.
    YamlParse {
        /// The YAML asset.
        file: PathBuf,
        /// Print one JSON document including every body.
        #[arg(long)]
        json: bool,
    },
}
