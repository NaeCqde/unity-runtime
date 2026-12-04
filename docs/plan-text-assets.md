# Plan: `.unity` / project files as the primary input, VRChat code split out

Recorded 2026-12-03 from the user's instructions:

> unity-asset の基本の入力は .unity などにしてほしい。vrchat 関連はライブラリを分けてください。

Decisions taken with the user:

* The core workspace keeps generic Unity handling: project text assets, `.unitypackage`, and bundle reading.
* `unity-export` (bundle → `.unitypackage`) and the avatar rig resolution (`unity-asset-model/src/rig.rs`,
  the `unity avatar` CLI command) move to a **separate repository** `/Volumes/D/work/vrchat-toolkit`.
* `unity-asset-model/src/classes/avatar.rs` is Unity's own `Avatar` class and stays in core.
* `unity-asset-package` stays in core: it is a generic archive format with no VRChat knowledge.

## Part 1 — text assets are first class

**Status: done** (2026-12-03). What shipped, and where it differs from the sketch below:

* Crate `unity-asset` with `TextAsset::read/write`, `TextDocument { class_id, file_id,
  type_name, val, source }`, `TextAsset::scene_objects()` and
  `unity_asset_model::scene::Scene::from_objects` (the shared assembly, in `unity-asset-model`;
  `TextAsset::scene_objects()` yields the `TextObject`s, `m_TagString` -> `m_Tag` included).
  Names are `TextAsset` / `TextDocument` rather than `Asset` / `AssetDocument`, to say that
  this is Unity's YAML text form of the same objects a bundle holds.
* The round trip is **byte-identical** for every Unity-written file, including scenes whose
  flow collections the emitter would wrap differently: a document keeps the chunk of text it
  came from (`src/split.rs`, `Split::join() == input`) and echoes it while untouched.
  `TextAsset::fidelity()` is the gate; `losses()` reports what the field tree cannot spell
  back (`bool` vs `int`, `f32` vs `f64`, byte blobs, `PPtr` vs struct, tags, `stripped`).
* Extensions: the table below, plus `.physicMaterial`, `.renderTexture` and `.meta` (importer
  metadata, kept verbatim), `.ab` as a bundle, and a `%YAML` sniff for anything else.
* Bundle-only commands stay bundle-only: `bundle-write`, `bundle-roundtrip`, `extract`,
  `retarget`, `retarget-check`, `package*`, `avatar`, `meshes`, `textures`, `formats`.
  These commands still exist and are unchanged for a bundle (they belong to the VRChat side and
  move with Part 2); no `avatars`/`format-check` command was ever added, so `avatars` is not a
  gap in this change.
* Unity 2022.3.22f1 acceptance (batchmode, `urs-v2022`, scratch `Assets/unity-asset-check/`,
  removed afterwards): a crate-written `.prefab` (6 objects, 4 bones) and `.unity` scene (3
  roots, 10 objects, 2 MeshRenderers, 1 light) import with 0 errors / 0 warnings, load with
  values intact, and Unity's own rewrite of the imported scene is byte-identical to the
  crate's file (the prefab's rewrite differs in two lines only: Unity renames the root
  GameObject to the asset file name, as it does for its own prefabs).
* No `unity prefab` command was added: `unity-asset scene` already accepts a `.prefab` (the same
  hierarchy view a bundle gets), so a new verb would only duplicate it.

Original sketch. Today every CLI command takes a bundle (`unity-asset scene <bundle>`). After this change the input is
whichever the path points at:

```
unity-asset scene   Assets/World/MyWorld.unity
unity-asset scene   Assets/Avatar/Avatar.prefab      # a prefab is a hierarchy too
unity-asset yaml    Assets/Avatar/Avatar.mat --json
unity-asset scene   some/bundle.vrca          # still works
```

Extension → reader:

| extension | reader |
|---|---|
| `.unity` `.prefab` `.asset` `.mat` `.anim` `.controller` `.mask` `.overrideController` `.physicMaterial` `.renderTexture` `.meta` | `unity-asset` crate (Unity text YAML) |
| `.unity3d` `.bundle` `.vrca` `.bytes` `.ab` | `unity-asset-io` (UnityFS) |
| anything else | text when the file starts with `%YAML`, else `unity-asset-io` |

### New crate `unity-asset`

* `Asset::read(path) -> Asset` / `Asset::write(path)`; `Asset` holds ordered
  `Vec<AssetDocument>` where `AssetDocument { class_id, file_id, type_name, val: Val }`.
* Parsing reuses `unity-asset-yaml::document::parse` (already returns `UnityDocument { class_id,
  file_id, ty, body }`) and `unity-asset-yaml-bridge::node_to_val` for the body. Writing uses
  `object_document` + `write_asset`, so `text → Val → text` is already the identity
  (`unity-asset-yaml-bridge` guarantees `Val → Node → text → Node → Val`).
* Per-asset YAML dialect details live here: the `%YAML 1.1` / `%TAG !u!` header, `--- !u!21 &1`
  document markers, `stripped` stubs, and the file ordering Unity writes.
* Type information: a text asset carries no type tree, so `node_to_val`'s spelling inference is
  used, with `read_asset_like` available when a template `Val` (from a bundle or from
  `unity-asset-model`) exists. Any loss must be reported, not silently accepted.

### Scene from text

`unity-asset-model::scene::Scene` is built from a `Resolver` over SerializedFiles. Add a constructor
that takes the ordered `Vec<Val>` of a text scene (the same shape `unity-asset` produces), so
`Scene` logic (hierarchy, world TRS, components, path hashes) works unchanged for `.unity`.

### CLI

Detect by extension in one place (`unity-asset-cli/src/input.rs`): return an enum
`Input::Bundle { .. } | Input::Text { .. }` plus a small adapter that exposes the object
iteration both readers need (`Input::objects()` -> `(class_id, path_id, class_name, &Val)`).
Every existing command keeps its flags and output format. Done for `info`, `ls`, `peek`,
`tree`, `objects`, `yaml`, `yaml-parse`, `materials`, `anims`, `scene`, `prefab`, `usage`.

## Part 2 — split the avatar/VRChat pipeline out

Move to `/Volumes/D/work/vrchat-toolkit` (own git repo, depends on `unity-asset` by path or by version):

* `crates/unity-export` → `vrchat-toolkit/crates/unity-export`
* `unity-asset-model/src/rig.rs` (humanoid + skeleton resolution) → `vrchat-toolkit/crates/unity-asset-rig`
* `unity-asset-cli/src/cmd/avatar.rs` → the vrchat CLI

Core keeps `unity-asset-model::classes::avatar::Avatar`, `unity-asset-package`, `unity-asset-io`, `unity-asset-yaml*`,
`unity-asset-codec` (DXBC parser + `Val`↔mesh view only), `unity-asset-retarget`.

`unity-asset-cli` must not reference `unity-export` after the split; the export command moves to the
vrchat CLI.

**Reconsidered 2026-12-05.** The export of a bundle into a `.unitypackage` is Unity's own format,
not VRChat's, so it came back: `vrchat-toolkit/crates/unity-export` (renamed `unity-extract`, then
`unity-asset-restore`) now lives here as `crates/unity-asset-restore`, and `unity-asset-rig` followed it. Its API sits
behind the feature `export`, which `unity-asset-cli` and the `vrchat` CLI enable; `unity-asset-cli` gained
`unity-asset package`. `vrchat-toolkit` keeps `vrchat-toolkit-api` and the `vrchat-toolkit` CLI, and depends on this
repository by git (`branch = "main"`, pinned in its `Cargo.lock`).

## Order of work

1. ~~Wait for the `unity-asset-retarget` implementation to land~~ (done).
2. ~~`unity-asset` + extension detection + scene-from-text (core)~~ (done, see Part 1).
3. ~~Cut `unity-export`, `rig`, `avatar` CLI into `/Volumes/D/work/vrchat-toolkit`; keep core green.~~
   (done: `vrchat-toolkit` has `crates/vrchat-toolkit-cli` with the `vrchat-toolkit` binary, on top of
   this repository's `unity-asset-rig` and `unity-asset-restore`: `avatar`, `package`, `package-read`, `package-unpack`. Core no longer
   references `unity-export`; `unity-asset-model::rig` is gone, `classes::avatar::Avatar` stays.)
4. ~~Remove the product-specific modules from `unity-asset-codec`~~ (done: only `dxbc/` and
   `mesh.rs` remain).
