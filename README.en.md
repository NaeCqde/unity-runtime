# unity-rs

English | [日本語](README.md)

A Rust reimplementation of a UnityPy-class library: fast, generic reading of Unity asset
bundles for speed and research. Stage **M2c** (`.unitypackage` export on top of M2b; plus the **write path**: SerializedFile + UnityFS writer and `bundle write`): container + SerializedFile + type-tree reader,
a typed model layer (`unity-model`: classes, scene graph, export) and an AI-friendly CLI. Nothing is hardcoded per class: values are decoded by walking the
type tree the bundle carries.

## Layout

```
Cargo.toml                    workspace (resolver 2, release: lto + codegen-units=1)
crates/unity-io/              library (deps: anyhow, lz4_flex 0.14.2, lzma-rust2 0.13, serde_json)
  src/bundle.rs               UnityFS container reader (header, blocks info, blocks, nodes)
  src/compression.rs          block (de)compression: none / LZMA / LZ4 / LZ4HC, parallel over blocks
  src/lzma.rs                 Unity's LZMA block format (5 property bytes + bare stream), `LzmaSettings`
  src/serialized.rs           SerializedFile header, object table, externals, object reads
  src/stype.rs                SerializedType (one type-table entry)
  src/typetree.rs             TypeTree / Node, blob + legacy parsing
  src/typetree_read.rs        generic value reader driven by a TypeTree
  src/value.rs                `Val`, the neutral value tree and its accessors
  src/json.rs                 Val -> serde_json with array/blob elision
  src/reader.rs               byte cursor (endianness, alignment, bounded counts)
  src/common_strings.rs       Unity's built-in type-tree string table
  src/class_ids.rs            class id -> name table
  src/sha256.rs               small SHA-256 (hashing node bytes without extra deps)
  src/writer.rs               byte writer (endianness, alignment, counts), inverse of `reader.rs`
  src/typetree_write.rs       `TypeTree::write_root`: `Val` -> bytes, inverse of `typetree_read.rs`
  src/serialized/             `parse.rs` (header/metadata), `write.rs` (`to_bytes`, `write_with`), `object.rs` (`Object`, `ObjectMut`)
  src/bundle_write.rs         `Bundle::to_bytes` / `write`, `WriteOptions` (UnityFS repack)
  src/bundle_table.rs         block table + directory encode, its compression policy, `WriteReport`
  src/bundle_edit.rs          `Edit`, `Change`, `Bundle::edit` / `edit_path`
  tests/                      typetree_reader.rs (unit tests), samples.rs (real bundles),
                              serialized_write.rs, bundle_write.rs (write path on the real samples),
                              lzma_rewrite.rs (one-LZMA-block rewrite of the retarget fixtures)
crates/unity-model/           typed layer over `Val` (deps: unity-io, unity-textures, png, serde_json, anyhow)
  src/math.rs                 Vec3 / Quat / Mat4 (f32): TRS, mul, transform_point, inverse, column-major JSON
  src/types.rs, fields.rs     PPtr, Aabb, Color, ...; the `Model` trait (`from_val` / `to_val`) and field helpers
  src/object.rs               `Resolver`: PPtr (file id + path id) -> `Object`, `typed::<T>()`, `.resS` lookup
  src/classes/                one module per class: game_object, transform, mesh (+ mesh_data, mesh_shapes),
                              texture, material, shader, animation_clip (+ animation_curves), avatar,
                              renderer (Mesh/SkinnedMeshRenderer, MeshFilter), animator (+ AnimatorController),
                              mono_behaviour
  src/scene/                  GameObject <-> Transform hierarchy: roots, local/world matrices, depth, paths, components
  src/export/                 mesh -> neutral JSON / OBJ+MTL, texture -> RGBA8 -> PNG, material -> JSON
  tests/                      scene.rs, assets.rs, roundtrip.rs (real sample bundles)
crates/unity-asset/          Unity project **text assets** as the primary input (deps: unity-yaml, unity-yaml-bridge, unity-io, anyhow)
  src/asset.rs                `TextAsset::read` / `write` / `to_text`: the ordered documents of one file, byte-identical round trip
  src/split.rs                header / `--- !u!<class> &<id>` markers / the newlines between them (`split().join() == input`)
  src/document.rs             `TextDocument { class_id, file_id, type_name, val, source }`: the field tree plus the text it came from
  src/fidelity.rs             `Fidelity` (round trip, line diffs) and `Loss` (what the field tree cannot spell back)
  src/scene.rs                text documents -> `unity_model::scene::Scene` objects (`m_TagString` -> `m_Tag`)
  src/diff.rs                 `unity diff`: two sides of documents paired by `(path id, class)`, compared by `Val`
  tests/round_trip.rs         every fixture in `tests/data/{2019,2022}` is byte-identical, plus field values and losses
crates/unity-textures/        texture decoding: BC, ASTC, PVRTC, Crunch, simple formats (deps: anyhow, texture2ddecoder)
crates/unity-yaml/            Unity text-YAML reader/writer (deps: anyhow only)
  src/document.rs             `parse`, `UnityDocument { class_id, file_id, type, stripped, body }`, `%YAML`/`%TAG` header
  src/node.rs                 `Node::{Null, Bool, Int, Float, Str, Flow, FlowSeq, Seq, Map}`, `Text` (quote style + raw spelling), `Number` (literal), builders, accessors
  src/parser.rs, syntax.rs    block parser (mappings, sequences, scalars) and its line-level helpers
  src/flow.rs                 `{...}` / `[...]` incl. flow collections wrapped over several lines
  src/quoted.rs, scalar.rs    quoted/block scalars and escapes; scalar classification, Unity float spelling
  src/emit.rs                 writer: indentation, `key: `, `- ` entries, flow wrapping after column 80
  tests/                      fixtures.rs (round trip), api.rs, robust.rs (malformed input), fixtures/ (13 small assets)
crates/unity-yaml-bridge/     `Val` <-> `Node` (deps: unity-io, unity-yaml)
  src/to_node.rs, from_node.rs   Val -> Node; Node -> Val (inferred, or typed by a template Val)
  tests/bundle.rs             every object of sample_b: Val -> Node -> text -> Node -> Val is the identity
crates/unity-package/         `.unitypackage` container (deps: anyhow, flate2 with the pure-Rust backend)
  src/tar.rs                  ustar writer/reader (no tar crate, no shelling out); reads GNU `L`, pax `path`, `prefix`
  src/package.rs              `Package`, `AssetEntry`: add_asset/add_folder/write/read/from_dir/unpack/problems
  src/meta.rs                 `Meta` builders (`prefab`, `native`, `texture`, `mono`, `folder`, `for_extension`) and readers
  src/guid.rs                 `Guid` (32 lower-case hex digits), v4-shaped from a SHA-256 digest
  tests/fixtures.rs           round trip of the real extracted package (skipped when absent)
crates/unity-codec/           generic DXBC bytecode decoding and Val<->Mesh buffer helpers (deps: unity-io, anyhow)
  src/dxbc/                   DXBC container, display/opcode/operand tables, program decoder
  src/mesh.rs                 `Mesh` vertex streams and index buffers out of a `Val`, and back (`patch_val`)
crates/unity-retarget/        Unity 2019.4 <-> 2022.3 conversion (deps: unity-io, anyhow, serde_json)
  src/version.rs              `Version` (2019.4.31f1 / 2022.3.22f1), container and SerializedFile numbers
  src/rule.rs, src/lit.rs     `Rule` (path, op, default literal, `lossy`, `verified`), `Op`, `Dir`; literal values
  src/rules/                  the rule table, one file per class id (mesh, material, texture2d, animation_clip,
                              transform, renderer, render_texture, sprite, shader, yaml_only, ...)
  src/trees.rs, src/trees/    the type trees each editor wrote (embedded blobs) and their hashes
  src/convert.rs              apply a class table to one `Val` tree (either direction)
  src/custom.rs               conversions that are not one field operation (material keywords, streamed curve
                              counts, RenderTexture depth formats, folded material ints)
  src/rebuild.rs              best-effort re-encoding of the unconvertible classes (Shader)
  src/retarget.rs             whole file: values -> type trees -> SerializedFile header -> container ->
                              `write_output` (the only function that creates a file; the input is read only)
  src/check.rs                `retarget check`
  src/report.rs, report/      the drop report: types, `to_json`, `markdown`
  tests/                      common/ (fixture pairing, leaf diffs), explain.rs (every difference), round_trip.rs,
                              headers.rs, guards.rs (the input is never written)
  examples/                   tree/field dumps used when the table was written
crates/unity-cli/             binary `unity`
  src/main.rs, cmd/*.rs       one module per subcommand (`cmd/bundle_write.rs`: `bundle write`, `cmd/yaml_parse.rs`: `yaml parse`)
  src/input.rs                `Input::open`: bundle or text asset, decided by extension, then by a `%YAML` sniff
  tests/cli.rs, tests/diff.rs  end-to-end tests of the binary
```

`unity-io` stays a pure parser: it has no dependency on `unity-codec` or on any texture decoder and
knows no class beyond the id table. All typed meaning lives in `unity-model`, which links
`unity-textures` (`crates/unity-textures`) for texture decoding.

## Library API

```rust
let bundle = unity_io::Bundle::open("avatar.vrca")?;       // UnityFS only
for file in bundle.files() {                                // &[SerializedFile]
    for obj in file.objects() {                             // &[ObjectEntry]
        let tree = file.type_tree(obj.class_id);            // Option<&TypeTree>
        let val  = file.read_object(obj)?;                  // Val (generic field tree)
    }
}
let blob = bundle.resource("CAB-xxxx.resS");                // Option<&[u8]>
```

Also: `Bundle::from_bytes`, `header()`, `blocks()`, `nodes()`, `node_bytes()`, `resources()`,
`SerializedFile::{class_counts, class_name, object_name, read_object_checked, layout_issues}`.
Malformed input returns `Err`, never panics. `UnityWeb`/`UnityRaw` bundles are rejected with a
clear message.

## Write path (`unity-io`)

```rust
let mut bundle = unity_io::Bundle::open("in.bundle")?;
let file = &bundle.files()[0];
let mut val = file.object(path_id).unwrap().read_val()?;          // Object::read_val
// ... change `val` ...
bundle.edit(&[unity_io::Edit::value(0, path_id, val)])?;          // (file index, path id, new Val)
bundle.write("out.bundle", &unity_io::WriteOptions::like(&bundle))?;
```

- `SerializedFile::to_bytes()` and `write_with(&[ObjectEdit { path_id, value }])`: header (both the
  version < 22 and the 48-byte version >= 22 layout), metadata, object table, scripts, externals,
  ref types, user information, object data. Type trees are written back as their **original bytes**
  (never regenerated); the gap between metadata and data, the padding between objects and any tail
  after the last object are kept; object offsets are recomputed from the new layout (identical when nothing changed size). Edited objects start on 8-byte boundaries (what Unity does).
- `TypeTree::write_root` is the exact inverse of the reader: every primitive, aligned `string`,
  `vector`, byte blobs, `TypelessData`, PPtr, `OffsetPtr`, `kAlignBytes` padding, arrays of structs.
  Integers are range-checked, a wrong `Val` kind is an error (no panic).
- `Object::read_val`, `ObjectMut::{read_val, set_val, replace_bytes}` (`Bundle::file_mut(i)`,
  `SerializedFile::object_mut(path_id)`) for surgical edits; `Change::Bytes` is the raw-body escape hatch.
- `Bundle::to_bytes(&WriteOptions)`, `Bundle::write(path, &options)`, `Bundle::edit`, `Bundle::edit_path`
  (writes through a temp file and renames), `Bundle::to_bytes_report` (the same bytes plus a
  [`WriteReport`] of what was chosen, JSON-printable through `WriteReport::to_json`).
  `WriteOptions { compression: None|Lz4|Lz4Hc|Lzma, block_size (default 128 KiB, 0 = one block),
  preserve_node_order, reuse_blocks, info_flag_bits, info_compression, lzma: LzmaSettings,
  inherit_lzma_dict, stream_hash }`; `WriteOptions::like(&bundle)` copies the compression, the block
  layout, the block-table stream hash and the LZMA dictionary of the source (so an unchanged bundle
  comes out byte-identical).
- LZMA blocks come from `lzma-rust2` (`src/lzma.rs`), not `lzma-rs`: preset 6 (0..9, `LzmaSettings`)
  and the dictionary inherited from the replaced block's property bytes, hence output within a
  fraction of a percent of Unity's own encoder (see the sizes below). Preset 2 is the faster
  trade-off; `LzmaSettings::new(2, dict)` reproduces it.
- `Bundle::rename_node(old, new)` / `rename_nodes(&[(old, new)])` rewrite directory paths (the
  uploader's CAB-name patch); node payloads and offsets stay as they were.
- With `reuse_blocks` (default) a block whose boundaries, compression type and decoded content are
  unchanged is copied as stored, as is an unchanged block table; `reuse_blocks: false` recompresses everything.

### Observed container layout (Unity 2022.3.22f1, sample_a and sample_b) and what is written

- Header: `UnityFS\0`, version 8, `5.x.x`, revision, total size, compressed/uncompressed table size,
  flags `0x243` = table compressed as LZ4 *labelled* LZ4HC (low bits `0x3`) + `0x200` (data start
  aligned to 16) + `0x40`; padded to 16 so the table starts at byte 64. Data blocks follow the table
  padded to 16; blocks are stored back to back with **no padding between them**; directory nodes tile
  the decompressed stream with no gaps. The table's 16-byte stream hash is all zeros in these files;
  `WriteOptions::stream_hash` (and `WriteOptions::like`) writes the source's value back.
- Unity wrote each sample as **one LZMA block** (block flags `0x41`) holding the whole stream
  (sample_b 65,269,451 B -> 12,653,270 B; sample_a 314,620,204 B -> 98,406,199 B).
- Inside a SerializedFile (version 22) objects start at multiples of 8 (offset % 16 is 0 or 8), the gap
  after an object is 0, 1, 4 or 5 bytes of zero padding; every object's `byte_size` is its exact
  type-tree size.
- A written bundle: LZ4 (default) or LZMA blocks of `block_size` bytes; a block that does not shrink
  under LZ4 is stored with type none; flags keep the `0x40` bit and the `0x200` padding rule.
- **The block table is always written compressed.** Every bundle measured keeps the low bits `0x3`
  whatever its blocks use, and passing a bundle made by VRChat's uploader through VRChat's own
  scan records the experiment "`block_info` uncompressed (type 0) -> VRChat scan failed" next to
  "LZ4 -> passed". So the writer keeps the source's table flavour (or `info_compression`, or
  LZ4HC-labelled LZ4) and copies the compressed bytes when the table did not change; it never
  falls back to flag bits 0, and a table
  that would *grow* under compression is an error rather than a stored one. `Compression::None` for
  the table is only reachable by asking for it explicitly (`info_compression: Some(None)`).

### Results on the real samples (`cargo test --release`, `unity bundle roundtrip`)

| check | sample_b (3330 objects) | sample_a (4919 objects) |
|---|---|---|
| every object: `Val -> bytes -> Val` strictly identical (f32 bits, NaN) | yes | yes |
| every object: encoded bytes == original bytes (so length == `byte_size`) | yes, 0 differ | yes, 0 differ |
| `SerializedFile::to_bytes` == original node bytes | byte-identical | byte-identical |
| repack as LZ4 / None / LZMA: node list (names, flags, sizes) and decompressed payloads | identical | identical (LZ4) |
| re-read repack: all `Val`s identical | 3330 / 3330 | 4919 / 4919 |
| repacking the repack gives the same bytes (idempotence) | yes (LZ4, None, LZMA) | yes (CLI, LZ4) |
| `.resS` sha256 after repack == original | yes (`735a6118...3d4a`) | yes (`ac3c86a4...d371`) |
| whole-file byte-identical with `WriteOptions::like` | **yes** (12,653,446 B) | **yes** (98,406,375 B) |

Whole-file identity is reached because unchanged blocks and the unchanged block table are copied as
stored. **Recompressed output differs from Unity's bytes by design**: LZ4 output (22.0 MB for
sample_b, 148.8 MB for sample_a) is a different codec, and LZMA output is a different encoder's bytes.
The first differing byte of a recompressed repack is at offset 34 (0-based; the total-size field of the header, for LZ4 and
LZMA alike), then the table sizes and flags (`0x243` -> `0x242` for LZ4: the table is labelled LZ4
instead of LZ4HC) and everything after the table, because the compressed bytes differ; the decompressed
content, node table and every object are identical. After an edit the single block changes (it holds
the whole stream), so it is recompressed; the table and header sizes are rebuilt. Edited objects may
change size: the following objects move and their table offsets are rewritten; resources are never
touched.

**Not preserved**: the compressed bytes when recompressing (see above). The block-table stream hash is
written as zeros unless `stream_hash` (or `WriteOptions::like`) carries the source's value. A
`UnityWeb`/`UnityRaw` or version < 17 file is rejected, never written.

### LZMA size: old vs new encoder (one LZMA block, `block_size: 0`, `reuse_blocks: false`)

`lzma-rs` 0.3.0 (the previous writer) emits an almost literal-only stream with a hard-coded 8 MiB
dictionary and property byte `0x16`; `lzma-rust2` 0.13 with preset 6 and the source's dictionary
(`inherit_lzma_dict`) is what the writer uses now. Block bytes; the new numbers are whole files.

| bundle | source | Unity's block | `lzma-rs` (old) | `lzma-rust2` preset 6 (new) |
|---|---|---|---|---|
| `/tmp/sm4task/sample_a.bundle` (98,406,375 B) | 98,406,375 | 98,406,199 | 163,792,946 (1.66x) | 98,484,161 (1.0003x) |
| `/tmp/sm4task/sample_b.bundle` (12,653,446 B) | 12,653,446 | 12,653,270 | 26,033,415 (2.06x) | 12,674,755 (1.0017x) |
| `crates/unity-retarget/tests/data/lzma/2022.bundle` | 46,328 | 46,168 | 135,723 (2.93x) | 47,381 (1.02x) |
| `crates/unity-retarget/tests/data/lzma/2019.bundle` | 47,375 | 47,222 | 132,842 (2.80x) | 47,269 (1.00x) |
| `crates/unity-retarget/tests/data/lz4/2022.bundle` | 123,253 | 123,077 (LZ4) | 135,723 (1.10x) | 47,004 (0.38x) |
| `crates/unity-retarget/tests/data/lz4/2019.bundle` | 114,629 | 114,462 (LZ4) | 132,842 (1.16x) | 47,269 (0.41x) |
| `crates/unity-retarget/tests/data/uncompressed/2022.bundle` | 372,032 | 371,872 (stored) | 135,723 (0.36x) | 47,004 (0.13x) |
| `crates/unity-retarget/tests/data/uncompressed/2019.bundle` | 369,127 | 368,976 (stored) | 132,842 (0.36x) | 47,269 (0.13x) |

Preset 2 (the fast trade-off) gives 53,275 B for `lzma/2022.bundle` (1.15x Unity) in 6 ms
instead of 47,381 B in 75 ms; preset 9 measures the same as 6. The block table shrinks in every case
(Unity's own tables: 173 -> 103 B, 153 -> 89 B, 153 -> 87 B, 153 -> 86 B, 219 -> 110..112 B for the
avatar bundles; this writer reaches 153 -> 93 B with `lz4_flex`).

## CLI: `unity`

**The input is whatever the path points at.** Every command takes one path (or several, for
`info`) and decides from the extension:

| extension | input |
|---|---|
| `.unity .prefab .asset .mat .anim .controller .mask .overrideController .physicMaterial .renderTexture .meta` | text asset (`unity-asset`) |
| `.unity3d .bundle .vrca .bytes .ab` | bundle (`unity-io`) |
| anything else | text asset when the file starts with `%YAML`, otherwise a bundle |

Text assets were Unity's original input format and are now the primary one: the same
`unity ls / peek / objects / tree / yaml / yaml parse / materials / anims / info / scene` commands
answer for a `.unity`, `.prefab`, `.asset`, `.mat`, `.anim`, `.controller`,
`.mask`, `.meta` or bundle node, with the same flags and the same JSON shapes (only names
that a bundle resolves through a `PPtr` stay `null` in text, because a text asset refers to
other *files*, not to objects inside the same file). Naming a `.prefab` is what `unity scene`
does for a bundle's prefab hierarchy too, so a prefab needs no separate command.
`bundle write`, `bundle roundtrip`, `extract`, `retarget`, `retarget check`, `package*`,
`avatar`, `meshes`, `textures` and `formats` need a bundle; they refuse a text asset with an
error that says so.

Every command takes `--json` and otherwise prints a compact human form; see **Output
contract** below for which stream carries what, and for the exit codes. `--strict` also turns
trailing bytes (type tree consumed less than the object's size) and layout problems into
errors.

### Subcommands never use a hyphen

A command is a noun plus, when it has one, a verb, separated by a space:
`unity bundle write`, `unity bundle roundtrip`, `unity retarget check`, `unity yaml parse`.
The single-word commands (`info`, `ls`, `tree`, `peek`, `formats`, `objects`, `extract`,
`retarget`, `scene`, `textures`, `meshes`, `materials`, `anims`, `yaml`, `get`, `paths`,
`set`, `diff`, `usage`) keep their spelling. There are no hyphenated spellings and no hidden
aliases for them: `unity bundle-write` is an unknown subcommand. The error envelope carries
the spaced name (`"command":"bundle write"`). A noun group is a plain `clap` subcommand
enum, so new groups (`unity package list`, `unity package unpack`, …) are added the same way.

`unity retarget` (the conversion) and `unity yaml` (the document dump) share their group with
their verb: a first argument that is not `check` or `parse` is the positional input.

## Output contract

Every subcommand follows one rule, and scripts and AI agents can rely on it:

**stdout is data only.** It carries either

1. exactly one JSON document, when `--json` is given, or
2. the produced **file bytes**, when `--out -` is given without `--json`.

Nothing else ever reaches stdout.

**Everything human-readable goes to stderr**, in both modes: the human result text, tables,
summaries, progress, warnings, log output. So without `--json`, a reporting command (`info`,
`ls`, `paths`, `tree`, …) prints its text on stderr and leaves stdout empty.

```sh
unity info a.bundle --json   > doc.json     # one JSON document, keys sorted
unity info a.bundle         2> report.txt   # stdout empty, report on stderr
unity set a.prefab --field m_Name --value Bot --out - > a.prefab   # bytes on stdout
```

* `--json` is a **global flag**: `unity --json <sub> …` and `unity <sub> … --json` both work.
* `--json` output is one document with sorted keys, numbers as numbers, paths verbatim, no
  colour or progress decoration on either stream, and byte-for-byte identical between runs.
* `formats` prints JSON without `--json` too; it is a histogram, and its JSON *is* its data.

### Errors

With `--json`, stdout gets exactly `{"error":"please read stderr"}` (one line) and stderr gets
exactly one object:

```json
{"error":{"message":"no field m_Nam in the document body; nearest existing sibling: m_Name",
          "kind":"usage","command":"get",
          "hint":"no field m_Nam in the document body; nearest existing sibling: m_Name"}}
```

`kind` is `usage`, `input`, `io` or `internal`; `command` names the subcommand; `hint` is
omitted when there is no suggestion. Without `--json`, stdout stays empty and stderr gets
`error: …` as before.

### Inputs

Every command that takes an input path also accepts `-` for standard input, and any path at
all: a named pipe (`mkfifo p`), `/dev/fd/N`, `/dev/stdin`, process substitution. The path is
opened and read to EOF into memory; nothing is stat-ed for a size, seek-ed or mmap-ed, so a
pipe works like a file. A command with two inputs (`diff`) may use `-` for at most one.

When the content type is ambiguous (no extension, stdin) the first bytes decide: `UnityFS\0`
is a bundle, `%YAML` or `--- !u!` is text. `--as-kind bundle|text` forces it; the error for content
that is neither names that flag as the way out.

### Outputs

`--out` may be a regular file, a named pipe, `/dev/fd/N` or `-` (stdout, only without
`--json`; with `--json` the command refuses with `hint:"pass --out <file> or drop --json"`).
Non-regular targets are written in one pass: no seek, no temporary file and rename, no reading
the path back, and no `--force` needed.

All byte-writing goes through one shared writer (`crates/unity-cli/src/write/`: `mod.rs` for the
destination and the report, `partial.rs` for the ranges, `file.rs` for `pwrite`, `atomic.rs` for
the whole-file replace). `retarget` is the one exception: `crates/unity-retarget` owns that write
(`retarget::write_output`), keeps the input read only and refuses `--output -`; a non-regular
`--output` is renamed over with a regular file, so `unity retarget` cannot stream to a pipe.

* a **whole-file write** is atomic: a temporary file in the same directory, `sync_all`,
  `rename` over the target, the original permissions kept;
* when a command knows which byte ranges it changed, **every range keeps its length**, and the
  target **is the very file those bytes came from** (`set --in-place` splices one range), only
  those ranges are written — `FileExt::write_at` (`pwrite`) on unix, `FileExt::seek_write` on
  Windows — and the file is `sync_all`-ed once: the inode does not change, no other byte is
  touched, and the file is neither read nor written whole;
* a length-changing edit, a command with no range information, or any *other* target (a new
  `--out` path, or a file `--force` replaces) writes the whole file;
* when the target already holds the new bytes nothing is written at all.

A partial write is **not atomic**: a crash in the middle leaves the file half edited, with the
new bytes in some ranges and the old ones elsewhere. That is why it happens only when `--out`
is the file the bytes were read from (the caller already owns that risk with `--in-place`) and
never for a file being created at another path.

No clone/reflink copy is used (`clonefile`, `FSCTL_DUPLICATE_EXTENTS_TO_FILE`): for a
length-changing edit every byte after the change moves, so a clone would not save an I/O either,
and the two platforms' clone APIs differ in ownership, alignment and failure modes. NTFS (where
a coalesced write of the changed ranges matters most) gets the `seek_write` range write; APFS
gets the same `pwrite` path when the file is edited in place.

Commands that report a write put it in their JSON document as

```json
"write":{"bytesWritten":11,"partial":true,"ranges":[[3306,11]]}
```

`bytesWritten` is the number of bytes actually written: the sum of the changed ranges on the
partial path, the file size on the whole-file path, and 0 with `"unchanged":true` when nothing
was needed. `partial` says which path was taken, `ranges` lists the written `[offset,length]`
pairs. The same numbers go to stderr as `wrote 11 bytes (1 ranges, partial)`.

### Exit codes

| code | meaning |
|---|---|
| 0 | success |
| 1 | nothing to report, or no difference (`diff`, `bundle roundtrip`, `get` on a missing path) |
| 2 | usage: the command line does not make sense |
| 3 | input: the asset cannot be read or is not what the command needs |
| 4 | I/O: writing the result failed |
| 5 | internal: the program contradicted itself |

### For AI agents

stdout is data only (JSON with `--json`, file bytes with `--out -`); read **stderr** for
everything a human reads. On failure stdout is `{"error":"please read stderr"}` and stderr
holds the error object with `kind`, `command` and, when there is one, `hint`.

| command | what it does |
|---|---|
| `unity info [--json] [--strict] <input...>` | nodes/documents, SerializedFile count for a bundle, Unity version (a text asset has none on disk), class inventory (class id, name, count); `--strict` parses every object |
| `unity ls <input> [--class ID\|Name] [--limit N] [--json]` | path ids, class, size, name when cheaply reachable (reads only up to `m_Name`) |
| `unity tree <input> --class ID\|Name [--index N] [--json]` | type tree of a class (bundle: from the type tree; text: the union of the parsed fields); `--index` picks a MonoBehaviour script variant |
| `unity peek <input> --class ID\|Name [--path-id ID] [--depth N] [--strict] [--json]` | one object's field tree, nested values summarised below `--depth` |
| `unity diff <a> <b> [--json] [--only-added\|--only-removed\|--only-changed] [--max-items N] [--path-id N] [--class C]` | what differs between two text assets or two bundles, document by document and field by field; exits 0 when they are equal, 1 when they differ, 2 on error |
| `unity formats <bundle>` | Texture2D histogram over `m_Width`/`m_Height`/`m_TextureFormat`/`m_MipCount` (always JSON) |
| `unity objects <bundle> --out DIR [--class C] [--max-bytes N] [--max-array N] [--strict] [--json]` | per-class `DIR/<id>_<Class>/objects.json` shaped `{"class","classId","count","objects":[...]}`; huge arrays and byte blobs become `{"elided":true,"len":N,...}`; identifying fields (names, ids, sizes, formats, PPtrs) are never elided |
| `unity bundle write <in> <out> [--compression none\|lz4\|lzma] [--json]` | repack: re-serialize every SerializedFile, copy resources byte-for-byte, recompress every block (default lz4); prints the node table (offset, flags, size, sha256), block summary, sizes, and the sha256 of input and output file |
| `unity bundle roundtrip <in> [--compression ...] [--json]` | read -> write -> read; reports per-node equality (name, flags, size, bytes), per-object `Val` equality, idempotence (second repack byte-identical) and whether a repack with the original settings reproduces the input file; exits 1 on any difference |
| `unity extract <bundle> --out DIR [--strict] [--json]` | writes every SerializedFile node and loose resource node (`.resS`, `.resource`, ...) plus `manifest.json` with size and SHA-256 |
| `unity retarget <in.bundle> <out.bundle> --to 2019.4\|2022.3 [--force] [--json] [--report PATH.md]` | converts a bundle to the other Unity version (values, type trees, SerializedFile header, UnityFS container) and always prints the drop report; the input file is never modified |
| `unity retarget check <bundle> --at 2019.4\|2022.3 [--json]` | reports every object, `serializedVersion` and container header that does not match the target version, without converting (read only) |

## Version retargeting (`unity retarget`)

`crates/unity-retarget` converts a bundle between Unity **2019.4.31f1** and **2022.3.22f1** in
both directions from one rule table. Every rule was measured by saving the same 15 fixtures with
both editors (`/Volumes/D/work/unity-version-diff`, read-only) and diffing the resulting `Val`
trees and type trees; nothing in the table is a guess unless it says `unverified`.

```sh
unity retarget in.bundle out.bundle --to 2022.3
unity retarget in.bundle out.bundle --to 2019.4 --report drop.md --json
unity retarget check bundle.bundle --at 2019.4 --json
```

* **The input is read only.** The result always goes to a *new* path: an output equal to the
  input is refused even with `--force`, an existing output is only replaced with `--force`, and
  `retarget check` writes nothing. Every file this crate creates comes from
  `retarget::write_output`; `tests/guards.rs` asserts the input's sha256 and mtime are unchanged
  by a run and that no other module opens a file for writing.
* **Losses warn and continue** (exit 0). The report lists what was dropped and what kept its
  value but changed meaning; the JSON variant carries the same fields with `"kind"`,
  `"lossy"`, `"verified"`, `"hits"`, `"lostHits"`.
* **The container is retargeted too**: UnityFS format 7 <-> 8, flags `0x43` <-> `0x243`,
  SerializedFile version 21 <-> 22, `unityVersion` `2019.4.31f1` <-> `2022.3.22f1`. A bundle
  whose objects are rewritten but whose header still says 22 is not a 2019 bundle, so every
  converted file is re-checked with `retarget check` against its target before it is written.

Rule table (`crates/unity-retarget/src/rules/`, one file per class id). `2019 -> 2022` is the way
the rows are written; the other direction is the inverse (`add` <-> `drop`, `rename` both ways):

| class | field | action (2019 -> 2022) | default / mapping | lossy | verified |
|---|---|---|---|---|---|
| Transform (4) | `(node)` | 1 <-> 2 | - | no | yes |
| Material (21) | `(node)` | 6 <-> 8 | - | no | yes |
| Material (21) | `m_ShaderKeywords` | one space-joined string <-> m_ValidKeywords; m_InvalidKeywords has no 2019 slot | - | yes | yes |
| Material (21) | `m_InvalidKeywords` | insert | [] | yes | yes |
| Material (21) | `m_SavedProperties/m_Ints` | integer properties become float properties on a downgrade | - | yes | no |
| Material (21) | `m_BuildTextureStacks` | insert | [] | yes | yes |
| MeshRenderer (23) | `m_StaticShadowCaster` | insert | 0 | yes | yes |
| MeshRenderer (23) | `m_RayTraceProcedural` | insert | 0 | yes | yes |
| MeshRenderer (23) | `m_EnlightenVertexStream` | insert | <struct of 2> | yes | yes |
| MeshRenderer (23) | `m_RayTracingMode` | value kept (changed meaning) | 0 / 3 | no | no |
| Texture2D (28) | `m_IsAlphaChannelOptional` | insert | false | yes | no |
| Texture2D (28) | `m_MipsStripped` | insert | 0 | yes | yes |
| Texture2D (28) | `m_MipmapLimitGroupName` | insert | "" | yes | yes |
| Texture2D (28) | `m_PlatformBlob` | insert | <0 bytes> | yes | yes |
| Texture2D (28) | `m_IgnoreMasterTextureLimit` | `m_IgnoreMasterTextureLimit` <-> `m_IgnoreMipmapLimit` | - | no | no |
| Texture2D (28) | `m_CompleteImageSize` | int <-> unsigned int | - | yes | yes |
| Texture2D (28) | `m_StreamData` | 1 <-> 2 | - | no | yes |
| Texture2D (28) | `m_StreamData/offset` | unsigned int <-> UInt64 | - | yes | yes |
| Texture2D (28) | `m_ColorSpace` | value kept (changed meaning) | 0 / 1 | no | no |
| Mesh (43) | `(node)` | 10 <-> 11 | - | no | yes |
| Mesh (43) | `m_CookingOptions` | insert | 30 | yes | yes |
| Mesh (43) | `m_StreamData` | 1 <-> 2 | - | no | yes |
| Mesh (43) | `m_StreamData/offset` | unsigned int <-> UInt64 | - | yes | yes |
| AnimationClip (74) | `(node)` | 6 <-> 7 | - | no | yes |
| AnimationClip (74) | `m_FloatCurves/*` | 1 <-> 2 | - | no | yes |
| AnimationClip (74) | `m_FloatCurves/*/flags` | insert | 0 | yes | yes |
| AnimationClip (74) | `m_PPtrCurves/*` | 1 <-> 2 | - | no | yes |
| AnimationClip (74) | `m_PPtrCurves/*/flags` | insert | 0 | yes | yes |
| AnimationClip (74) | `m_ClipBindingConstant/genericBindings/*/isIntCurve` | insert | 0 | yes | yes |
| AnimationClip (74) | `m_ClipBindingConstant/genericBindings/*/isSerializeReferenceCurve` | insert | 0 | yes | yes |
| AnimationClip (74) | `m_MuscleClip/m_Clip/data/m_StreamedClip` | 1 <-> 2 | - | no | yes |
| AnimationClip (74) | `m_MuscleClip/m_Clip/data/m_StreamedClip` | curveCount unsigned int -> UInt16 + new discreteCurveCount: from the type tree only, not verified by a round trip | - | yes | no |
| RenderTexture (84) | `(node)` | 3 <-> 5 | - | no | yes |
| RenderTexture (84) | `m_IsAlphaChannelOptional` | insert | false | yes | no |
| RenderTexture (84) | `m_EnableRandomWrite` | insert | false | yes | yes |
| RenderTexture (84) | `m_ShadowSamplingMode` | insert | 2 | yes | yes |
| RenderTexture (84) | `m_DepthFormat` | enum 1 <-> GraphicsFormat 90 measured; other values are inferred | - | yes | no |
| RenderTexture (84) | `m_TextureSettings/m_Aniso` | value kept (changed meaning) | 0 / 1 | no | no |
| SkinnedMeshRenderer (137) | `m_StaticShadowCaster` | insert | 0 | yes | yes |
| SkinnedMeshRenderer (137) | `m_RayTraceProcedural` | insert | 0 | yes | yes |
| SkinnedMeshRenderer (137) | `m_RayTracingMode` | value kept (changed meaning) | 0 / 3 | no | no |
| Sprite (213) | `m_Bones/*/guid` | insert | "" | yes | no |
| Sprite (213) | `m_Bones/*/color` | insert | <struct of 1> | yes | no |

Nothing to convert (measured, no rule): `AssetBundle` (142) differs only in the path ids each build
assigns; `AvatarMask` (319) is byte identical; `GameObject` (1), `Animator` (95) and
`AnimatorController` (91) carry no changed field.

Unconvertible: `Shader` (48) — the type tree is restructured (1481 <-> 2324 nodes) and the
compiled programs are version specific.  The object is re-encoded against the target tree: the
bundle loads, the shader payload is meaningless, and the run warns.  Not lossy-optional: nothing
in the file can restore it, a shader must be compiled by the target editor.

YAML-only differences (no bundle type tree, so no rule; listed in `rules/yaml_only.rs`):
`Transform.m_RootOrder` (removed) / `m_ConstrainProportionsScale` (added) with `serializedVersion`
2 in YAML, `Material.m_Parent` / `m_LockedProperties`, `AnimationClip.m_EditorCurves[].flags`,
`MeshRenderer.m_AdditionalVertexStreams`, and the `TextureImporter` `.meta` version 11 -> 12 with
11 new importer fields — no `.meta` file is written by this crate, so the last one is **not
implemented** here.

Round trip (`tests/round_trip.rs`): `2022.3 -> 2019.4 -> 2022.3` returns every value of every
converted type except one leaf per texture, `Texture2D.m_IsAlphaChannelOptional`: 2022.3 wrote
`true` on the three compressed (DXT1) textures, the 2019.4 default is `false`, and that default is
one of the `unverified` ones. Every other difference the round trip produces sits on a `lossy`
rule path; 8 of the 15 converted classes carry a `lossy` rule and the rest carry none.

**Acceptance (Windows editors, 2019.4.31f1 windowed and 2022.3.22f1 `-batchmode`).** The
retargeted bundles load with the same assets and the same field values as the editor's own bundle:

| bundle | editor | assets | failures | meshes | materials | textures | clip | prefab |
|---|---|---|---|---|---|---|---|---|
| editor's own (control) | 2022.3.22f1 | 16 | 0 | 1024 v, 5766 tri | Standard / 0 keywords | 64x64 mips 7, DXT1 | 1.0 s, 0 curves | 4 children, 6 transforms |
| 2019 -> 2022 (retargeted) | 2022.3.22f1 | 16 | 0 | 1024 v, 5766 tri | Standard / 0 keywords | 64x64 mips 7, DXT1 | 1.0 s, 0 curves | 4 children, 6 transforms |
| editor's own (control) | 2019.4.31f1 | 16 | 0 | 1024 v, 5766 tri | Standard / 0 keywords | 64x64 mips 7, DXT1 | 1.0 s, 0 curves | 4 children, 6 transforms |
| 2022 -> 2019 (retargeted) | 2019.4.31f1 | 16 | 0 | 1024 v, 5766 tri | Standard / 0 keywords | 64x64 mips 7, DXT1 | 1.0 s, 0 curves | 4 children, 6 transforms |

Offline gate: on the three fixtures of each version the rule table explains **72 of 72**
(uncompressed, lz4) and **71 of 71** (lzma) differing leaves in both directions; no difference
is left unexplained and the converted tree equals the target editor's tree leaf for leaf.

## Unity YAML (`unity-yaml`, `unity-yaml-bridge`)

```rust
let docs = unity_yaml::parse(&text)?;                   // Vec<UnityDocument>
let name = docs[0].body.get("m_Name").and_then(|n| n.as_str());
docs[0].body.map_insert("m_Name", unity_yaml::Node::str("Cube"))?;
let text = unity_yaml::to_string(&docs);                // header + `--- !u!<class> &<fileId>` framing

let doc = unity_yaml_bridge::object_document(class_id, path_id, &val);   // bundle object -> document
let yaml = unity_yaml_bridge::write_asset(&doc);
let back = unity_yaml_bridge::read_asset_like(&yaml, &val)?;             // typed by the original Val
```

`parse` then `to_string` of an untouched file is **byte-identical**: scalars keep their
spelling (`Number` keeps its literal, `Text` its quote style and wrapped lines). All 16 Unity
text assets of the real export (164 documents, an 11,050-line prefab included) round-trip;
the prefab parses in about 5 ms. Flow collections are broken after a comma once the line is
wider than 80 columns (libyaml's rule, continuation indent +2), which is what Unity does for
long `{fileID, guid, type}` references. Empty values are `key: `, only LF is written (CRLF is
accepted on input), comments are accepted and dropped. Unsupported, with a line/column error:
anchors/aliases, tags other than the document `!u!`, complex keys, tab indentation.
Malformed input returns `Err` (truncation and mutation tests, nesting is capped); no `panic`.

Bridge spelling (details in the `unity_yaml_bridge` docs): `Bool` -> `0`/`1`, floats in the
shortest round-trip form (`Infinity`/`NaN` like Unity), empty string -> `key: `, `Bytes` ->
lower-case hex, `Arr` -> block sequence, `x/y/z/w` and `r/g/b/a` structs -> one-line flow, a
`PPtr` -> `{fileID: <path id>}` (a non-zero file index adds `m_FileID: n`, as a bundle has no
GUIDs). Nothing is added or renamed, so a `Val` that went through YAML and is read back with
`read_asset_like` is *identical* (variants and float bits included); the text alone cannot say
`bool` vs `int` or `f32` vs `f64`, which is why the original `Val` serves as the type template
(`read_asset`, without a template, infers: ints, `f32` when the text is the shortest `f32`
spelling, `PPtr` for `{fileID: n}`).

| command | what it does |
|---|---|
| `unity yaml <bundle> --out DIR [--check] [--json]` | every object as `DIR/<ClassId>_<pathId>.asset` (one Unity YAML document) plus `manifest.json` (class, classId, fileId, size); `--check` re-parses each file and reports `byteIdentical` (re-emit equals the file) and `valIdentical` (read back equals the object); any failure exits non-zero |
| `unity yaml parse <file> [--json]` | documents of a YAML asset (class id, file id, type, field count), `byteIdentical` re-emit status; `--json` includes every body (object keys sorted) |

Fixture origin: `crates/unity-yaml/tests/fixtures/` holds 13 small assets copied from the
real Unity export of the "harusame Shabon Angel Set" `.unitypackage` extracted at
`/Volumes/D/work/unity-yaml-fixtures/<guid>/asset` (read-only; `UNITY_YAML_FIXTURES` overrides
the path for the full 16-file test). Copy name = guid: `New_Material.mat` 1d42c9a0…, `VRCExpressionParameters.asset` 7f3d8db2…,
`VRCExpressionsMenu.asset` 46d49814…, `VRCExpressionsMenu_1.asset` 35ab9ba9…, `buibble_1.mat` 3166c3e1…,
`habataki.anim` dd20a751…, `shabon_wing.controller` 74070e08…, `shape1..4.anim` 1045df9e… / 54ad08e5… / fbf87def… / 72ff9b9f…,
`wing_growL.anim` a6269f3b…, `wing_growR.anim` 1ffeb803…. The three prefabs (about 240-270 KB each) are not copied.

## Text assets (`unity-asset`)

A **text asset** is Unity's YAML serialization of the objects a bundle holds — `.unity`,
`.prefab`, `.asset`, `.mat`, `.anim`, `.controller`, `.mask`, `.overrideController`,
`.physicMaterial`, `.renderTexture`, and importer `.meta` files (kept verbatim: they carry no
objects).

```rust
let scene = unity_asset::TextAsset::read(path)?;        // ordered Vec<TextDocument>
for doc in scene.documents() {
    println!("{} {} {}", doc.class_id(), doc.file_id(), doc.type_name());
    let name = doc.val().get("m_Name").and_then(Val::as_str);
}
assert!(scene.fidelity().byte_identical);                // text -> TextAsset -> text
scene.write(other)?;

// The hierarchy of a `.unity` scene or a `.prefab`, with the bundle path's assembly code.
let objects = scene.scene_objects();
let refs: Vec<unity_model::scene::TextObject> = objects
    .iter()
    .map(|o| unity_model::scene::TextObject {
        class_id: o.class_id,
        file_id: o.file_id,
        class_name: &o.type_name,
        val: &o.val,
    })
    .collect();
let scene = unity_model::scene::Scene::from_objects(&refs)?;   // hierarchy, world TRS, components
```

**The round trip is the gate**: `text -> TextAsset -> text` is byte-identical for every
file Unity wrote. Each document keeps the chunk it came from and echoes it, so a file the
emitter would spell differently (a scene wraps long `m_Children` lists on every element, a
prefab on the first) still reproduces exactly; `TextAsset::emitter_fidelity()` reports those
cases instead of hiding them. Editing a document (`TextDocument::val_mut`, `set_val`) makes
it write from its field tree.

What text cannot represent is **reported, not guessed** (`TextAsset::losses()`, `Loss` per
document, `unity yaml parse --json`): `1` is `bool` or `int`, `1.0` is `f32` or `f64`, an
all-zero string is a byte blob or a string, `{fileID: 5}` is a `PPtr` or a plain struct,
`{x: 1, y: 2, z: 3}` is a Vector3 or a plain struct, and `m_TagString: Player` names a tag the
text does not define (a bundle has the index, text has the name; `m_Tag = Manager::tag_index`
converts for the built-in tags). Spelling follows the same rule: `{fileID: 1, guid: ..., type: 2}`
and other short flow mappings come back as block mappings, and `00000000000000000000000000000000`
as `0`. Unity's importer reads a block mapping as well as a flow one, so an edited asset still
loads, but the text no longer looks exactly like Unity's (the acceptance run edited documents
that hold no references, so this spelling difference was not exercised in Unity). `stripped` documents are placeholder objects of a
prefab instance: they are kept, written back unchanged, and expose class/file id but no
fields. An unknown class id keeps its document, its fields, and its class name as
`"<name>"` when the list knows it (otherwise the id alone) — nothing is dropped.

### Field commands (`unity get`, `unity paths`, `unity set`)

Reading and changing one field of one document, for a script or an agent.

| command | what it does |
|---|---|
| `unity get <file> --field P [--path-id N] [--class C] [--json]` | one field, its value and its kind; exits 1 when the path does not exist, naming the nearest existing sibling |
| `unity paths <file> [--path-id N] [--class C] [--max-depth D] [--json]` | every field path of a document (that document only with `--path-id`, every document otherwise), leaves and containers, arrays as `name[i]` |
| `unity set <file> --field P --value V [--kind auto\|int\|float\|string\|bool] (--out F \| --in-place) [--force] [--json]` | replaces one field and writes the file back |

`--path-id` is optional when the file holds exactly one document that matches, or when only one
of the matching documents has the field; otherwise the error lists the candidates. `--class` takes
an id or a name. The three commands need a text
asset (a bundle is refused: `is a UnityFS bundle: it has no text documents, fields or field
paths (a bundle cannot answer this); pass the .prefab/.asset/.unity text asset instead`).

**Path grammar**: field names separated by `/` (or `.`), array elements as `[i]` or `.i`.
`m_Name`, `m_SavedProperties/m_TexEnvs[0]/first`, `m_Children.2`, `m_Floats`,
`m_CorrespondingSourceObject/m_FileID`. No leading or trailing separator, no empty segment.

**References** are values, not structs: `--value '{fileID: 2100000, guid: <32 hex>, type: 2}'`,
`--value '{fileID: 2100000}'` (any member order, or the members one per line — still written as
Unity's single-line flow map, `fileID` first). `get` returns them as `kind: "ref"` with
`{"fileID","guid","type"}`. A guid must be 32 hex digits and a type an integer, or the command
refuses and writes nothing.

Editing keeps Unity's own spelling: flow maps and sequences stay flow (`{x: 1, y: 2}`,
`{fileID: …, guid: …, type: 2}`, `[]`), plain scalars stay plain, quoted ones keep their quotes, and
ids keep their digits (`00000000000000000000000000000000` does not become `0`). Only the edited
lines change — the other chunks of the file are written back verbatim. What the text dialect
really cannot say is reported, not hidden: a set string that must be quoted, a `-0` set as `0`,
and a wide flow item Unity left unwrapped while the writer wraps past column 80.

**`--json` shapes**:

```
get   {"pathId","class","field","kind","value"}
paths {"documents":[{"pathId","class","paths":[...]}]}
set   {"pathId","class","field","old","new","changed":bool,"bytes":N,"documentsChanged":N}
```

`kind` is `bool`, `int`, `uint`, `float`, `string`, `bytes`, `ref`, `object`, `array` or
`empty`. The text form of `get` is `GameObject &564584836897337511 m_Name = "empty_a" (string)`;
text `paths` labels each block with `# <class> &<pathId>` when more than one document is listed.

**`set` rules**

- Exactly one of `--out` (a new file; an existing one needs `--force`) and `--in-place` (refused
  when the file is not writable). Nothing is written when the value or the path is refused.
- The edit goes into the document's parsed nodes, so the document is re-emitted with Unity's
  own spelling and the edited line is the only line that changes. Every other document of the
  file is echoed from the chunk it came from, so it cannot change at all.
  `crates/unity-cli/tests/cli.rs` asserts this by chunk: editing one `m_Name` of
  `2022/fixture_prefab.prefab` moves exactly one line of exactly one document.
- `--kind auto` (the default) keeps the kind the field already has; an explicit `--kind`
  converts. A struct or array is replaced as a whole from a flow literal
  (`--field m_Materials --value '[]'`, `m_Materials --value '[{fileID: 2100000, guid: ..., type: 2}]'`).
- `set` reports `changed: false` and `documentsChanged: 0` when the value was already there.

**What cannot be set** (loud error, no silent kind change)

| case | error |
|---|---|
| a reference struct as a whole | `it is the reference struct '{fileID: 0}'; the text spells a reference as '{fileID: ...}' or '{fileID, guid, type}', which the field tree reads as 'm_FileID'/'m_PathID', so a reference is read-only for 'set'` |
| a member of a reference struct | `the text spells the enclosing reference as '{fileID: 0}' while the field tree names its members 'm_FileID'/'m_PathID'` |
| a byte blob | `it is a byte blob, which the text dialect only spells as a hexadecimal string` |
| `--kind int` with `true`/`false` | `the text dialect spells booleans 0 and 1, so a bool field is an int field here; pass 1 or 0` |
| `--kind float` with an integral spelling (`3`) | `the text dialect would read it back as an int; write '3.0'` |
| `--kind` nothing else (`vector`) | `unknown --kind "vector": use auto, int, float, string or bool` |

Text scene acceptance (Unity 2022.3.22f1, batchmode, scratch `Assets/unity-rs-check/` in
`urs-v2022`, deleted again afterwards): a crate-written `.prefab` (6 objects, 4 bones, a
SkinnedMeshRenderer reading `grid_mesh_skinned`) and a crate-written `.unity` scene (3 roots,
10 objects, 2 MeshRenderers, 1 light) import with **0 errors and 0 warnings**, load with every
field value intact (world positions `1,2,3` / `1.5,2,3` / `1.5,2.25,3`, skybox
`Default-Skybox`), and Unity's own rewrite of the imported scene is **byte-identical** to the
file the crate wrote. The prefab's rewrite differs in exactly two lines — Unity renames the
root GameObject to the asset file name (`m_Name: fixture_prefab` -> `crate_prefab`), which it
does for the editor's own prefab too.

Fixture origin: `crates/unity-asset/tests/data/{2019,2022}/` are Unity-written assets from
`/Volumes/D/work/unity-version-diff/<version>/Assets/fixtures/` (read-only) — `fixture_prefab.prefab`,
`fixture_material.mat`, `fixture_animator.controller`, `fixture_avatar_mask.mask`,
`fixture_rotation.anim`, `fixture_properties.asset`. Each is asserted byte-identical after a
text -> `TextAsset` -> text round trip, and their field values are asserted against the
tables in the test file.

## Diffing two assets (`unity diff`)

```sh
unity diff a.prefab b.prefab
unity diff old.bundle new.bundle --json --max-items 20
unity diff a.mat b.mat --only-changed --class Material
```

* **Pairing.** Documents pair by `(path id, class)` — the `&<id>` marker of a text asset, the
  object-table entry of a bundle. A document only one side has is reported as added or removed
  whole. A key that occurs twice (two SerializedFiles of one bundle) pairs in the order found,
  and the surplus is added/removed.
* **Value-level, not text-level.** Both sides are read as `Val` and compared by meaning, so two
  spellings of one value are equal: `{fileID: 1}` and `{m_FileID: 0, m_PathID: 1}`, `0`, `0.0`
  and `-0`, `1` and `1.0`, `1` and `true` (the text form cannot say which of the two a field is).
  Field order is not a value; an array compares by index. A reference into another file (one that
  names a `guid`) is not a local `PPtr`, so it compares as the members it is spelled with.
* **Field paths** are the ones `unity paths` prints
  (`m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture`). A path only one side has is reported
  whole, at its topmost field, not leaf by leaf.
* **Bundles** compare the same way, object by object, through `unity-io`'s bundle reader and the
  type trees the file carries. A bundle and a text asset are refused: their document sets share
  no vocabulary (type tree values vs. inferred text values), so nothing would pair.
* **Exit code**: 0 equal, 1 different, and the usual 2/3/4/5 for usage, input, I/O and
  internal failures — `diff`'s convention, so `unity diff a b && ...` works.
* Text output is one short header per document (`SkinnedMeshRenderer &8962456486344264816`, in
  the order the documents pair) plus one indented line per change; no colour, no pager.
  `--max-items N` truncates every list to N entries, keeps `summary` counting everything, sets
  `"truncated": true` and says `... 9 more document(s) (--max-items 2)` in text mode; without
  it nothing is truncated.
* `--path-id`, `--class` select the documents on both sides (same syntax as the other commands);
  `--only-added`, `--only-removed`, `--only-changed` keep one kind of difference, and then only
  the documents that still have one are printed.

```json
{"added":[{"pathId":1,"class":"GameObject"}],"removed":[],
 "documents":[{"pathId":2100000,"class":"Material",
   "changes":[{"field":"serializedVersion","old":6,"new":8}],
   "added":[{"field":"m_Parent","value":{"fileID":0}}],
   "removed":[{"field":"m_ShaderKeywords","value":""}]}],
 "summary":{"documentsAdded":1,"documentsRemoved":0,"documentsChanged":1,
   "fieldsChanged":1,"fieldsAdded":1,"fieldsRemoved":1,"truncated":false}}
```

The lists hold at most `--max-items` entries each (`added`/`removed` are the documents that only
one side has, `documents` the paired ones).

### Worked example: the two `fixture_prefab.prefab` fixtures

`tests/data/2019/fixture_prefab.prefab` and `tests/data/2022/fixture_prefab.prefab` hold the
same prefab (6 GameObjects, 6 Transforms, MeshFilter, MeshRenderer, SkinnedMeshRenderer, 4
bones), written by each editor. Comparing them directly:

```sh
unity diff crates/unity-asset/tests/data/2019/fixture_prefab.prefab \
           crates/unity-asset/tests/data/2022/fixture_prefab.prefab
--- crates/unity-asset/tests/data/2019/fixture_prefab.prefab
+++ crates/unity-asset/tests/data/2022/fixture_prefab.prefab
- GameObject &270816770842710737
- Transform &7346570344885982224
- GameObject &2169255674435054914
...
+ GameObject &564584836897337511
+ Transform &4862685196660239448
+ GameObject &1184683113564397282
...
```

15 documents removed, 15 added, none paired; exit code 1.

**Every path id is new** (hundreds of digits apart) and the material/mesh guids the two files
reference differ as well, so nothing pairs and all 15 documents are reported removed and 15
added (exit code 1). That is the truthful answer at path-id granularity: Unity keeps an
object's path id while editing inside one project, but the two fixtures were written by two
editors in two projects, so the two files share no document identity. The diff says "different
files", not "what changed" — for what changed, align the ids:

```sh
cp 2019/fixture_prefab.prefab /tmp/a.prefab      # then rewrite each &<id> in /tmp/a.prefab to the
cp 2022/fixture_prefab.prefab /tmp/b.prefab      # 2022 &<id> of the document with the same m_Name
unity diff /tmp/a.prefab /tmp/b.prefab
Transform &1777448046451428445
  + serializedVersion: 2
  + m_ConstrainProportionsScale: 0
  - m_RootOrder: 1
MeshFilter &6754163031488558944
  m_Mesh/guid: "f8ebbe8ed911d2c409b7618e896704d0" -> "be49f584648f4844fbf50d13738909ef"
MeshRenderer &6150892076344937840
  m_Materials[0]/guid: "54c14353f9d75fb46a565c7474da520f" -> "21c673bb45f421749adbdc869fd2ca18"
  + m_StaticShadowCaster: 0
  + m_RayTraceProcedural: 0
  + m_AdditionalVertexStreams: {"fileID":0}
SkinnedMeshRenderer &8962456486344264816
  m_RayTracingMode: 0 -> 3
  m_Materials[0]/guid: "1d1a510b2ff9fea478991a63305d1f30" -> "66392054bb57d5e4f8294a78be8ce872"
  m_Mesh/guid: "f24c50788527b654396647302f4519dd" -> "d8484ad328c031941813dc300af0725e"
  + m_StaticShadowCaster: 0
  + m_RayTraceProcedural: 0
```

`Transform` gains `serializedVersion: 2` and `m_ConstrainProportionsScale: 0` and loses
`m_RootOrder`, for all 6 transforms; every renderer gains `m_StaticShadowCaster: 0` and
`m_RayTraceProcedural: 0`, the MeshRenderer gains `m_AdditionalVertexStreams: {fileID: 0}`, and
the SkinnedMeshRenderer's `m_RayTracingMode` moves `0 -> 3`. The `guid` lines are not a version
difference: the two projects hold different materials and mesh assets.

What the retarget crate claims and what this diff shows, field for field (its rules are written
for bundles, so it converts nothing here; the `yaml_only` list exists only to record what the
editors' text says):

| `crates/unity-retarget/src/rules/` | claim | `unity diff` on the aligned pair |
|---|---|---|
| `yaml_only.rs` `Transform` | `m_RootOrder` removed, `m_ConstrainProportionsScale` added, `serializedVersion 2` | `+ serializedVersion: 2`, `+ m_ConstrainProportionsScale: 0`, `- m_RootOrder: N`, on all 6 transforms |
| `renderer.rs` 23, 137 | `m_StaticShadowCaster` and `m_RayTraceProcedural` added | `+ m_StaticShadowCaster: 0`, `+ m_RayTraceProcedural: 0` |
| `renderer.rs` 23/137 | `m_RayTracingMode` 0 (2019) vs 3 (2022), marked `unverified` | `m_RayTracingMode: 0 -> 3` (the only pair of these two fixtures so marked) |
| `yaml_only.rs` `MeshRenderer` | `m_AdditionalVertexStreams` in YAML, `m_EnlightenVertexStream` in the binary tree | `+ m_AdditionalVertexStreams: {"fileID":0}` |
| `yaml_only.rs` `Material` | `m_Parent`, `m_LockedProperties`, `m_ModifiedSerializedProperties` added | `+` all three, plus `m_ValidKeywords`/`m_InvalidKeywords` for the dropped `m_ShaderKeywords` |

The fixtures that do keep their path ids (`Material &2100000`, `Texture2D &2800000`,
`RenderTexture &8400000`, `AnimatorController &9100000`) diff at field level with no help —
the Material pair below shows the `m_ShaderKeywords` -> `m_ValidKeywords`/`m_InvalidKeywords`
and `m_Parent` changes the rules describe. One real run, 2019 vs 2022 `mat_standard.mat`:

```sh
$ unity diff crates/unity-asset/tests/data/2019/mat_standard.mat \
               crates/unity-asset/tests/data/2022/mat_standard.mat; echo "exit=$?"
--- crates/unity-asset/tests/data/2019/mat_standard.mat
+++ crates/unity-asset/tests/data/2022/mat_standard.mat
Material &2100000
  serializedVersion: 6 -> 8
  m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture/guid: "f9ae5cff1496e9a4caf0fd98b958692c" -> "3117f353d5c63f14ab0468afde0123e7"
  + m_SavedProperties/m_Ints: []
  + m_Parent: {"fileID":0}
  + m_ModifiedSerializedProperties: 0
  + m_ValidKeywords: []
  + m_InvalidKeywords: []
  + m_LockedProperties: ""
  + m_BuildTextureStacks: []
  - m_ShaderKeywords: ""
exit=1
```

and with `--json` (reformatted from one line, `summary` unchanged):

```json
{"added":[],"removed":[],
 "documents":[{"pathId":2100000,"class":"Material",
   "changes":[{"field":"serializedVersion","old":6,"new":8},
              {"field":"m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture/guid",
               "old":"f9ae5cff1496e9a4caf0fd98b958692c",
               "new":"3117f353d5c63f14ab0468afde0123e7"}],
   "added":[{"field":"m_SavedProperties/m_Ints","value":[]},
            {"field":"m_Parent","value":{"fileID":0}},
            {"field":"m_ModifiedSerializedProperties","value":0},
            {"field":"m_ValidKeywords","value":[]},
            {"field":"m_InvalidKeywords","value":[]},
            {"field":"m_LockedProperties","value":""},
            {"field":"m_BuildTextureStacks","value":[]}],
   "removed":[{"field":"m_ShaderKeywords","value":""}]}],
 "summary":{"documentsAdded":0,"documentsRemoved":0,"documentsChanged":1,
   "fieldsChanged":2,"fieldsAdded":7,"fieldsRemoved":1,"truncated":false}}
```

Two bundles compare the same way, by the objects of every SerializedFile (`Shader &…`, then its
field paths); `unity diff a.unity3d b.unity3d` exits 0 when the objects are equal. A bundle
against a text asset is refused with exit code 3 and a message saying which two kinds were
given.

## Model API (`unity-model`)

```rust
let bundle = unity_io::Bundle::open("avatar.vrca")?;
let resolver = unity_model::Resolver::new(&bundle);
let scene = unity_model::scene::Scene::build(&resolver)?;       // hierarchy, local + world matrices
for n in &scene.nodes { /* n.path, n.depth, n.world_position, n.components */ }
let skinned = scene.renderer(&resolver, node)?;                  // Option<Renderer>
let mesh: Mesh = resolver.typed(file_index, skinned.mesh.unwrap())?;
let positions = mesh.positions()?;                               // channel decoding via m_VertexData
let png = unity_model::export::texture::texture_png(&resolver, &tex)?;   // incl. .resS + Crunch
let json = unity_model::export::mesh::mesh_json(&mesh)?;         // neutral JSON
```

Every class implements `Model::{from_val, to_val}`; fields not modelled are kept in a
`Residual`, so `to_val(from_val(v))` reproduces `v` exactly (checked on every object of the
samples for GameObject, Transform, Mesh, Texture2D, Material, Shader, AnimationClip, Avatar,
MeshRenderer/SkinnedMeshRenderer, MeshFilter, Animator, AnimatorController, MonoBehaviour).
Matrices are column-major; OBJ export negates x and flips winding (Unity is left-handed).

New commands (all take `--json`; `--out` ones also write `manifest.json`):

| command | what it does |
|---|---|
| `unity scene <input> [--json]` | hierarchy root -> children with local TRS, world position, component classes, depth histogram (`.unity` scene, `.prefab`, or a bundle) |
| `unity textures <bundle> --out DIR [--json]` | one PNG per Texture2D (`.resS`-streamed and Crunch included), manifest with dims/format/source nodes |
| `unity meshes <bundle> --out DIR [--obj] [--json]` | per-mesh neutral JSON (+ `.obj`/`.mtl`), channel report, nodes using the mesh |
| `unity materials <input> [--json]` | shader name, typed properties, texture slots with resolved PNG names, users (text: properties and `PPtr` ids, names stay `null`) |
| `unity anims <input> [--json]` | clips: bindings (path hash resolved against the scene, class), streamed/dense/constant curve stores |

## `.unitypackage` export (moved to `/Volumes/D/work/vrchat-rs`)

The `.unitypackage` export (`vrchat package`, `vrchat package-read`, `vrchat package-unpack`)
and the avatar rig resolution (`vrchat avatar`, `unity-rig`) now live in the separate repository
`/Volumes/D/work/vrchat-rs`, which depends on these crates by path. `unity-io` and its parsers
stay here. The sections below describe that pipeline and are kept as the reference for it.

Stage scope: build the container and wire references. Opening the result in a real Unity is a
later stage; nothing here was validated by Unity.

**Container.** gzip of a ustar archive: for every GUID a directory entry `<guid>/` (trailing
slash, mode 0755) and the files `<guid>/asset`, `<guid>/asset.meta`, `<guid>/pathname`
(no trailing newline), optional `<guid>/preview.png`; folders have no `asset`. Names carry no
`./`, uid/gid 0, one fixed mtime (`DEFAULT_MTIME` = 2024-01-01T00:00:00Z), standard checksums,
entries sorted by GUID. The gzip stream comes from `flate2` (pure-Rust backend) with fixed
settings.

**Metas.** `fileFormatVersion: 2`, `guid`, then the importer block in the key order of the real
package: `PrefabImporter` (.prefab), `TextureImporter` (.png: `sRGBTexture` from the Texture2D,
`alphaIsTransparency: 1`, `textureFormat: 1`, `textureCompression: 0`), `NativeFormatImporter`
with `mainObjectFileID` (.asset .mat .anim .controller .mask), `MonoImporter` (.cs),
`DefaultImporter` (folders, `folderAsset: yes`); each ends with `userData: `,
`assetBundleName: `, `assetBundleVariant: `.

**Asset set** (what `vrchat package` writes):

| bundle objects | asset | main `fileID` |
|---|---|---|
| each root Transform with its GameObject, children, components | `.prefab`, one document per object, ids = the bundle path ids | the objects' own ids |
| Material | `.mat` | 2100000 |
| Texture2D (decodable, 2D) | `.png`, 8-bit RGBA through `unity-textures` | 2800000 |
| AnimationClip | `.anim` | 7400000 |
| Mesh | `.asset` | 4300000 |
| Avatar (9000000), AvatarMask (31900000), AnimatorController (9100000) | `.asset` / `.mask` / `.controller` | Unity's fixed id of the class |
| MonoBehaviour outside a prefab (ScriptableObject, StateMachineBehaviour) | `.asset` | 11400000 |
| `Assets/<bundle>` and `Assets/<bundle>/<Class>` | folder assets | - |

**Pathnames.** `Assets/<bundle name>/<Class>/<name or path id>.<ext>`; `<bundle name>` is the
file stem of the bundle. Illegal characters (`/ \ : * ? " < > |`, control characters) become
`_`, blanks and dots are trimmed at both ends; an empty name uses the path id; a pathname that
collides (case-insensitive) gets `_<path id>`. Prefabs live in `Assets/<bundle>/Prefab/`.
Every pathname is in the manifest.

**GUIDs.** `sha256(bundle name 00 class 00 key 00)` reshaped as a v4 GUID (version and variant
bits set); `key` is the main object's decimal path id (the root Transform for a prefab, the
pathname for a folder). Same bundle name and content give the same GUIDs and, with the fixed
mtime and gzip settings, a byte-identical archive.

**References.** Every `PPtr` is rewritten by `Linker`: null stays `{fileID: 0}`; a target inside
the same asset becomes `{fileID: n}`; a target in another exported asset becomes
`{fileID: <local id>, guid: <guid>, type: 2}` (`type: 3` for imported files: textures, shaders,
scripts). Nothing is dropped silently: a pointer whose target is not exported is written as
`{fileID: 0}` and counted in the manifest (`droppedReference` by class pair), a compiled shader
without a `--shader-map` entry becomes `missingShader`, a MonoBehaviour whose script is not in
`--script-map` becomes `unresolvedScript` (assembly, namespace, class), an unknown class is
listed under `rejected` with its reason. Map files: `{"Hidden/lilToon": "<guid>"}` or
`{"name": {"guid": "<guid>", "fileID": 4800000}}`; script keys are `Assembly:Namespace.Class`,
`Namespace.Class` or `Class`.

**Manifest** (`--json`): `bundleName`, `pathnameScheme`, `totals`, per-class counts
(`total = inPrefab + asAsset + rejected`), `assets` (guid, pathname, class, bytes, objects),
`references` (null / local / crossAsset / script / shader / dropped and the asset-to-asset
edges), `rejected`, `unresolved` (`missingShader`, `unresolvedScript`, `droppedReference`),
`archive` (path, bytes, entries).

**Results** (this machine): `sample_b` 3330 objects -> 2440 entries (20.3 MiB), 864 objects in
2 prefabs, 2428 as assets, 38 rejected (20 MonoScript, 10 Shader, 7 AudioClip, 1 AssetBundle);
`sample_a` 4919 objects -> 2321 entries (193.8 MiB), 2536 in 3 prefabs, 2308 as assets, 75 rejected.

**Known fidelity gaps** (a Unity import still needs these; none is guessed):

- *Scripts*: no script GUIDs exist. Every VRCSDK component (VRCAvatarDescriptor, PhysBone,
  Contact, constraints, expression menus/parameters, animator-state behaviours) is written as a
  MonoBehaviour with `m_Script: {fileID: 0}` and listed under `unresolvedScript`; supply the
  project's `.cs` GUIDs with `--script-map` (the importing project needs the VRCSDK installed).
- *Shaders*: compiled shaders cannot become `.shader` source; materials reference the shader
  only through `--shader-map`, else `{fileID: 0}` + `missingShader` (the material then renders magenta).
  lilToon / poiyomi / custom shaders must come from the project.
- *Audio*: AudioClip is not converted; AudioSource and MonoBehaviour pointers to clips are
  dropped (`droppedReference`).
- *Animation*: AnimationClips (and AnimatorControllers) are written in the bundle's runtime form
  (`m_Clip` streamed/dense/constant stores; the editor curve lists `m_FloatCurves`, ... are
  empty); the manifest marks each such asset with a `note`. Unity may not play them, or may
  rebuild them only after a re-import; converting the runtime curves back to editor curves is not done.
- *Textures*: only the first mip, decoded to RGBA8 (lossy formats such as DXT/ASTC are decoded
  and stored as lossless PNG; formats `unity-textures` cannot decode, non-2D textures
  and Cubemap/RenderTexture are rejected with a reason);
  the importer is a default 2D block with the sampler settings read back, so compression and
  platform overrides are not reproduced.
- *Meshes*: written as a native `.asset` YAML in the Unity 2022.3.22f1 editor layout (see
  "Unity-2022 layout" below); compressed vertex data stays as in the bundle; no `.fbx`, and
  no `ModelImporter` settings.
- *Animator state machines*: state-machine behaviours are exported as standalone `.asset`
  documents, not embedded in the controller's states; an AnimatorController asset keeps its
  type-tree shape, which Unity may refuse to read until validated.
- *Scene objects that are no prefab member* (RenderTexture, Cubemap, loose components) are
  rejected; prefab-instance modifications, nested prefabs and `stripped` documents are not
  generated (the bundle holds the flattened result).
- *Previews*: no `preview.png` is written.
- *Not validated in Unity*: class-specific fields that exist only in the editor
  (`m_PrefabInstance`, `m_CorrespondingSourceObject`, layout version differences) are
  written as zero/absent; the import has to be checked in a real Unity.

## Unity-2022 layout (moved: `vrchat-rs/crates/unity-export/src/shape`)

A first real import (Unity 2022.3.22f1, 0 errors) showed every `Mesh` with 0 vertices: the
hex payload had been written *into* `m_DataSize`. Fixes, checked against Unity's own output
(`vrchat-rs/crates/unity-export/tests/fixtures/refmesh.asset`, `refprefab.prefab`):

- **`TypelessData`** is `Val::Typeless`. Unity writes `<key>: <byte count>` and, at the same
  indentation, `_typelessdata: <hex>` (`m_DataSize`). An empty payload writes `<key>: 0`
  alone, with no `_typelessdata` line (the reader maps that back to an empty `Typeless`).
  Of the TypelessData fields in `sample_b` only two exist: `Mesh.m_VertexData.m_DataSize`
  (YAML as above) and `Texture2D.image data` (exported as PNG, never YAML). `m_StreamData`
  is a plain `{offset, size, path}` struct, not TypelessData. Shader blobs are not exported.
- **Integer vectors** `vector<UInt16/UInt32>` (`m_BoneNameHashes`,
  `m_VariableBoneCountWeights.m_Data`, `AvatarMask.m_Mask`, ...) are one hex string, empty
  ones `key: `; `vector<UInt8>` (`m_IndexBuffer`) likewise. MonoBehaviour arrays stay lists.
- **Re-layout**: `reshape` rebuilds Mesh (`serializedVersion: 11`, submesh entries with
  `serializedVersion: 2`, `m_VertexData` `serializedVersion: 3`, `m_StreamData`
  `serializedVersion: 2`), GameObject (6, `m_TagString` from the runtime `m_Tag`),
  Transform (2, `m_ConstrainProportionsScale`, `m_LocalEulerAnglesHint`),
  MeshRenderer/SkinnedMeshRenderer (editor GI fields; SMR `serializedVersion: 2`) and
  Animator (`serializedVersion: 5` first, as Unity writes it) in the key order of the
  reference files. Editor-only fields the bundle lacks get Unity's defaults; bundle fields
  with no place (runtime lightmap indices, `m_Tag`, ...) are dropped.
- **Deviations**: custom tags (`m_Tag` > 6) fall back to `Untagged` (needs the project's
  TagManager); `MeshRenderer`/`MeshFilter` layouts follow the SMR renderer block, no reference
  file was available; Mesh keeps the bundle's `m_CompressedMesh` and `m_MeshMetrics`
  values; `m_MeshOptimizationFlags` defaults to 1.
- **Animator controller**: `sample_b`'s only Animator has `m_Controller: {fileID: 0}` *in the
  bundle* (VRChat keeps the controllers in the avatar descriptor's playable layers), so
  Unity's `animatorsWithController 0` is faithful, not a loss. The pointer is written as a
  `{fileID, guid, type: 2}` reference whenever the bundle has one.
- Tests: `vrchat-rs/crates/unity-export/tests/shape_diff.rs` (key skeletons of Mesh, SkinnedMeshRenderer,
  Animator, Transform, GameObject vs the Unity-authored files; `m_DataSize` + `_typelessdata`
  length check) and `unity-yaml-bridge/tests/typeless.rs`.

## Gates

```
cargo build --offline --release
cargo test  --offline --release
cargo clippy --offline --all-targets -- -D warnings
cargo fmt --check
cargo tree -p unity-io      # no `codec`, no `texture2ddecoder`
```

Tests need the sample bundles under `/tmp/sm4task` (`sample_a`, `sample_b`, `reference_a`, `reference_b`); the sample-based tests skip when they are absent.

## Verification notes

- Inventory of `sample_b` is asserted exactly (3330 objects, 20 classes); `sample_a` (4919) and
  `reference_b` (3216) parse with 0 failures and 0 trailing bytes.
- Node bytes: the prototype binary `vrca-up` has no `extract` command and writes no node
  slices, so a throwaway program linked against the prototype's container reader
  (`codec::bundle::read_bundle`) dumped the nodes of `sample_a`; their SHA-256 and sizes are
  pinned in `crates/unity-io/tests/samples.rs` and match this library byte for byte.
  The test additionally asserts stability across two opens.
- Text assets: every file in `crates/unity-asset/tests/data/{2019,2022}` (20 files, 206 KB,
  from Unity 2019.4.31f1 and 2022.3.22f1) is asserted byte-identical after
  `text -> TextAsset -> text`; a Unity 2022 authored `.prefab` from
  `/Volumes/D/work/unity-yaml-fixtures/unity-authored/refprefab.prefab` reproduces too.
- Unity import check (2022.3.22f1 batchmode, `urs-v2022`): six files — three crate-written,
  three written by the editor itself — imported with 0 errors and 0 warnings; the crate's
  `.unity` and the editor's rewrite of it are byte-identical.
