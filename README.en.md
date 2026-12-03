# unity-rs

[日本語](README.md) | English

A set of Rust libraries, plus the `unity` command, that read and write Unity asset bundles (UnityFS)
and Unity project text assets.

Nothing is hardcoded per class. Values are restored by walking the type tree the bundle itself
carries, so any class can be read as long as it has a type tree.

## What it reads

- **UnityFS containers**: header, block info, blocks, nodes. Blocks may be uncompressed, LZMA, LZ4 or
  LZ4HC; decompression runs per block, in parallel. LZ4 and LZ4HC are the same codec; only the label
  on disk differs.
- **SerializedFile**: header, object table, external references, type table, type tree.
- **Any object**: turned into a neutral value tree (`Val`) by walking the type tree.
- **Text assets**: `.unity` `.prefab` `.asset` `.mat` `.anim` `.controller` `.mask`
  `.overrideController` `.physicMaterial` `.renderTexture`. Import `.meta` files are kept byte for byte.
- **`.unitypackage`**: a gzipped ustar archive. Per-GUID directories (`asset`, `asset.meta`,
  `pathname`, optional `preview.png`) can be read and written. There is no CLI subcommand; use the
  `unity-package` crate.
- **Textures**: `Texture2D` decoded to RGBA8. Formats handled include the uncompressed ones such as
  RGBA32/ARGB32/BGRA32/RGB24/Alpha8/R8/R16/RG16/RGB565/RGBA4444, BC1 to BC7, ASTC (4x4 to 12x12),
  ETC1/ETC2, EAC, PVRTC 2bpp/4bpp, ATC, Unity's Crunch (DXT1/DXT5), and the half and float formats.
  Streamed textures (`.resS`) are resolved too.
- **Shaders**: compiled `DXBC` containers and D3D10/SM4 instruction streams, read without a GPU or an
  external disassembler.
- **Meshes**: vertex streams and index buffers taken out of `Mesh` objects.

Broken input returns an error; it does not panic. `UnityWeb` and `UnityRaw` are rejected with a clear
message.

## What it writes

- **Repacking bundles**: a loaded `Bundle` is re-serialized and written back with the compression you
  choose (none, LZ4, LZMA). `Bundle::edit` replaces only the values you changed.
- **SerializedFile and UnityFS writers**: `Bundle::to_bytes` / `Bundle::write` and `WriteOptions`.
  Node bytes come out identical to the original bundle.
- **Text assets**: a file read is written back as is (`text → TextAsset → text` is byte identical).
  A single field can be changed and saved.
- **Version conversion results**: 2019.4 and 2022.3, in both directions (`unity retarget`).
- **`.unitypackage`**: bytes determined only by the content (GUID order, fixed mtime, uid/gid 0).
- **Images and meshes**: textures to PNG, meshes to neutral JSON and OBJ/MTL.

Parts you did not edit are left alone. Text assets write back the chunks they read, and bundles are
re-serialized with only the edited values replaced.

## Crates

| Crate | Role |
|---|---|
| `unity-io` | Reading and writing UnityFS containers and SerializedFiles. Walks the type tree into a `Val` and back to bytes |
| `unity-model` | Typed class layer on top of `Val`. Reference resolution through `Resolver`, scene graph, mesh/texture/material export |
| `unity-textures` | Decoding texture formats to RGBA8 (rows in Unity's memory order, that is, bottom up) |
| `unity-yaml` | Reading and writing Unity's text YAML. Keeps document order and spelling |
| `unity-yaml-bridge` | Converting between `Val` and YAML nodes |
| `unity-asset` | Reading and writing text assets as a sequence of documents. Field editing and `diff` live here |
| `unity-package` | Reading and writing `.unitypackage`. Handles tar and gzip itself |
| `unity-codec` | Helpers for DXBC shader bytecode and mesh buffers |
| `unity-retarget` | Converting between 2019.4 and 2022.3, and checking the result |
| `unity-rig` | resolves humanoid bone names and `m_TOS` to scene graph nodes |
| `unity-restore` | exports a bundle as a `.unitypackage`: prefabs, materials, textures, clips, meshes, with GUID wiring |
| `unity-cli` | the `unity` binary |

The tables `unity-restore` reads live in `data/` at the root of this repository: `shader-map.json`
(299 entries) and `script-map.json` (35 entries). VRChat's own rows are not here; they live in
`vrchat-rs`'s `data/`, and its `vrchat-restore` layers them on top.

`unity-io` stays a pure parser. It depends neither on the texture decoder nor on code that knows a
particular product. Knowing what a class means starts at `unity-model`.

## CLI

Subcommand names in `unity` use no hyphens. Only commands that need a verb are nested.

| Command | What it does |
|---|---|
| `unity info <BUNDLE>...` | Nodes, number of SerializedFiles, Unity version, class breakdown |
| `unity ls <BUNDLE>` | Object list (file, path ID, class, name) |
| `unity tree <BUNDLE> --class <C>` | Type tree of a class |
| `unity peek <BUNDLE> --class <C>` | Field tree of one object |
| `unity formats <BUNDLE>` | Histogram of `Texture2D` width, height, format and mip count (always JSON) |
| `unity objects <BUNDLE> --out <DIR>` | `objects.json` per class |
| `unity extract <BUNDLE> --out <DIR>` | SerializedFile nodes and resource nodes, with a manifest |
| `unity bundle write <IN> <OUT>` | Reads back, re-serializes, recompresses. Prints the node table and hashes |
| `unity bundle roundtrip <BUNDLE>` | Writes and reads back, reporting whether nodes and objects match |
| `unity retarget <IN> <OUT> --to <V>` | Converts to another Unity version |
| `unity retarget check <BUNDLE> --at <V>` | Reports what does not match the target version, without converting |
| `unity scene <BUNDLE>` | GameObject hierarchy. Local TRS, world transform, components, depth distribution |
| `unity textures <BUNDLE> --out <DIR>` | Every `Texture2D` to PNG, with a manifest |
| `unity meshes <BUNDLE> --out <DIR>` | Meshes to neutral JSON (`--obj` adds OBJ/MTL) |
| `unity materials <BUNDLE>` | Materials. Shader, typed properties, resolved textures |
| `unity anims <BUNDLE>` | `AnimationClip` bindings, classes, curve storage |
| `unity yaml <BUNDLE> --out <DIR>` | Every object written as `<ClassId>_<pathId>.asset` |
| `unity yaml parse <FILE>` | Lists or dumps the documents of a text asset |
| `unity get <FILE> --field <P>` | Value and kind of one field |
| `unity paths <FILE>` | Field paths of a text document (where it can be read and written) |
| `unity set <FILE> --field <P> --value <V>` | Replaces one field and writes the file back |
| `unity diff <A> <B>` | Compares two assets document by document |

There are two global flags.

- `--json`: write exactly one JSON value on stdout. It may go before or after the subcommand.
- `--as-kind <bundle|text>`: read every input as the given kind instead of guessing from the name.

## Output contract

- Stdout is data only. With `--json` that is one JSON value; with `--out -` it is the content of the
  generated file.
- Every human-readable line goes to stderr.
- On failure with `--json`, stdout is `{"error":"please read stderr"}` and stderr is an error object
  with `kind`, `command` and, when there is one, `hint`.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | `unity diff` found the two assets differ |
| 2 | Usage error (flag value, argument combination) |
| 3 | Input cannot be read, or does not fit the command |
| 4 | Output could not be written |
| 5 | Internal inconsistency |

## Input kinds

The kind of input follows the extension.

- Text assets: `.unity` `.prefab` `.asset` `.mat` `.anim` `.controller` `.mask`
  `.overrideController` `.physicMaterial` `.renderTexture` `.meta`
- Bundles: `.unity3d` `.bundle` `.vrca` `.bytes` `.ab`

Any other extension is decided by content: a leading `%YAML` means text, otherwise a bundle. `-`
(stdin), named pipes and `/dev/fd/N` also work as input; when the kind cannot be decided, pass
`--as-kind`.

## Examples

```bash
# Look inside a bundle
unity info avatar.vrca
unity ls avatar.vrca --class 28 --limit 20

# Take out textures and meshes
unity textures avatar.vrca --out out/tex
unity meshes avatar.vrca --out out/mesh --obj

# Read and change one field of a text asset
unity paths Assets/Scenes/Main.unity --class GameObject
unity get Assets/Scenes/Main.unity --field m_Name
unity set Assets/Scenes/Main.unity --field m_Name --value Cube2 --out /tmp/Main.unity

# Compare two versions (exit code 1 when they differ)
unity diff old/Main.unity new/Main.unity --only-changed

# Rewrite a bundle and check the round trip
unity bundle write in.bundle out.bundle --compression lz4
unity bundle roundtrip out.bundle

# Convert a 2022.3 bundle to 2019.4 and keep the dropped items as Markdown
unity retarget in2022.bundle out2019.bundle --to 2019.4 --report drops.md
```

## As a library

```rust
let bundle = unity_io::Bundle::open("avatar.vrca")?;      // UnityFS only
for file in bundle.files() {
    for obj in file.objects() {
        let tree = file.type_tree(obj.class_id);          // Option<&TypeTree>
        let val = file.read_object(obj)?;                 // Val (generic field tree)
        println!("{} {}", obj.path_id, val.get("m_Name").is_some());
    }
}
let blob = bundle.resource("CAB-xxxx.resS");               // Option<&[u8]>
```

To change a bundle, build the value tree again and replace it.

```rust
let mut bundle = unity_io::Bundle::open("in.bundle")?;
let file = &bundle.files()[0];
let mut val = file.object(path_id).unwrap().read_val()?;
// edit val
bundle.edit(&[unity_io::Edit::value(0, path_id, val)])?;   // (file index, path ID, new Val)
bundle.write("out.bundle", &unity_io::WriteOptions::like(&bundle))?;
```

## Text assets and field editing

A text asset is the YAML form of the same objects a bundle holds. `unity-asset` reads one file as an
ordered sequence of documents and keeps class IDs, file IDs, class names and a typed field tree.

```rust
let asset = unity_asset::TextAsset::read("Assets/Scenes/Main.unity")?;
for doc in asset.documents() {
    println!("{} {} {}", doc.class_id(), doc.file_id(), doc.type_name());
}
assert!(asset.fidelity().byte_identical);   // text -> TextAsset -> text
```

**A byte-identical round trip is the acceptance test.** Files written by Unity come back identical
through `text → TextAsset → text`. Each document remembers its original chunk and returns it, so
different spellings are reproduced too (scenes wrap long `m_Children` lists per element, prefabs wrap
only the first). When the editor would pick a different spelling, `TextAsset::emitter_fidelity()`
reports it. Once a document is edited, it is written from the field tree.

Information that text cannot express is reported rather than guessed (`TextAsset::losses()`,
`unity yaml parse --json`). For example, whether `1` is a `bool` or an `int`, whether `1.0` is an
`f32` or an `f64`, and whether `{fileID: 5}` is a `PPtr` or a plain struct cannot be decided from the
text alone. `stripped` documents (prefab instance placeholders) are kept as they are. Documents with
unknown class IDs keep their fields and class name too.

`unity get`, `unity paths` and `unity set` read and write one field of one document.

```bash
unity get Main.unity --field m_Name --path-id 1234 --json
unity paths Main.unity --class GameObject --max-depth 3
unity set Main.unity --field m_Name --value Cube2 --in-place
```

`--path-id` may be omitted when exactly one document matches. `unity set` rewrites only the edited
documents and writes the others back as the bytes it read. `--kind auto|int|float|string|bool`
decides how the value is parsed.

## diff

`unity diff` compares two assets document by document, pairing them by `(path ID, class)`. It compares
values, not text, so two spellings of one value (`{fileID: 1}` and `{m_FileID: 0, m_PathID: 1}`, `0`
and `-0`, `1` and `true`) count as equal. Both sides must be text assets or both must be bundles. If
anything differs, the exit code is 1.

`--only-added`, `--only-removed`, `--only-changed`, `--path-id` and `--max-items` narrow the output.

## Converting Unity versions

`unity-retarget` converts bundles between 2019.4 and 2022.3. A per-class-ID rule table is written in
the 2019 to 2022 direction and applied both ways. A conversion rebuilds values, type trees,
SerializedFile headers and the UnityFS container in that order, and encodes with the target version's
type tree.

- Input is read-only. The result always goes to a new path. Overwriting an existing output needs
  `--force`.
- Conversions that a single field cannot express (material keywords, animation stream counts,
  `RenderTexture` depth formats, and so on) are handled with dedicated code.
- Classes the rule table marks as non-convertible (Shader) are rewritten with the fields that could
  be kept, in the shape of the target type tree.
- Dropped items can be kept as Markdown with `--report <PATH>`. The same content is available as JSON.
- `unity retarget check` lists objects, `serializedVersion` values and container headers that do not
  match the version, without converting.

## Tests

```bash
cargo test --workspace
```

There are 313 tests: unit tests per crate, plus integration tests that use real sample bundles.

- The 20 text assets (252 KB) in `crates/unity-asset/tests/data/{2019,2022}` must survive a byte
  identical round trip.
- The 13 files in `crates/unity-yaml/tests/fixtures` check the parser and writer round trip and how
  broken input is handled.
- `crates/unity-retarget/tests/data/uncompressed/{2019,2022}.bundle` check the conversion round trip
  and that the input is not modified.
- The real samples are expected in `/tmp/sm4task` (`sample_a.bundle`, `sample_b.bundle`,
  `reference_b.bundle`). Where they are missing, those tests print one line and are skipped.

`sample_b.bundle` is also checked against a fixed breakdown of 3330 objects in 20 classes.

## Development

```bash
cargo build --release
cargo test --release
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

`cargo tree -p unity-io` shows that `unity-io` does not depend on the texture decoder.

## License

MIT.
