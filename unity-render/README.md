# unity-render

A general-purpose renderer for Unity inputs, built as a rebuild of the broken
[vrchat-toolkit](https://github.com/NaeCqde/vrchat-toolkit) `view` reference,
[Swamp Viewer](https://viewer.avatarrecovery.com). It loads any Unity input and draws it the way
Unity's play mode does: textured, skinned, animated and lit meshes in a window you can orbit.

It is **not** limited to `.vrca`. Every Unity input the
[unity-asset](https://github.com/NaeCqde/unity-asset) library reads loads into the same render
scene:

| Input | What it is |
|---|---|
| `.bundle` / `.assets` | a UnityFS bundle: meshes, textures, materials, animations |
| `.vrca` | a VRChat asset bundle, the format the old viewer showed |
| `.unitypackage` | a Unity package archive of assets |
| `.unity` | a Unity scene |
| a project directory | a whole Unity project, loaded through its asset database |

## The shape of it

Four crates here, split so that nothing but drawing needs a GPU and nothing but loading needs the Unity
reader:

- **`unity-render-core`** — the render-scene data model and everything that *fills* it: the loaders
  for each input format, the uGUI canvas data model, frustum culling and LOD settings, procedural
  primitives and the orbit camera. It contains no Unity-format parsing of its own — every field read
  out of a bundle or scene goes through typed-class accessors on [`unity-asset`](https://github.com/NaeCqde/unity-asset), which owns the formats. No GPU, no window; it runs and is tested anywhere.
- **`unity-scene`** — the per-frame *evaluation* layer between a loaded scene and the renderer:
  scene framing, animation-clip sampling into bone poses, bone skinning on the CPU, and the whole
  uGUI runtime (layout solving, mesh tessellation from canvas batches, hit-testing, glyph atlases).
  It depends on core's model and on `unity-asset`, never on the GPU crate.
- **`unity-render-gpu`** — the wgpu renderer: a pipeline that draws a render scene with textures,
  bone skinning, animation and lighting, to a window surface or to an offscreen PNG. It prefers a
  hardware adapter and falls back to a CPU software adapter (Mesa's lavapipe, or SwiftShader), so it
  also runs with the integrated graphics disabled or on a headless machine.
- The CLI lives outside this directory now: `crates/unity-toolkit-cli` at the
  repository root provides the `unity-toolkit` binary, whose `render`
  subcommand is the former `unity-render` CLI (load an input, open a window,
  or write one frame to a PNG with `--png`), next to the `asset` subcommand
  (the former `unity-asset` CLI).
- **`unity-render-game`** — the `orb-runner` binary: a third-person arena game on top of the
  renderer. A procedural arena of static decor plus uniquely-identified dynamic meshes (orbs,
  chasers, player) that the match moves every frame through `GpuScene::set_static_instance_model`
  and `set_skinned_model`; WASD/drag/wheel/jump input, a seven-segment HUD drawn through the custom
  UI layer, and an offscreen `--render-png` mode. Pass `--avatar path.vrca` to replace the capsule
  body with an animated avatar at skinned ordinal 0.

## As a library on Android / iOS / ARM

The library crates — `unity-render-core`, `unity-scene` and
`unity-render-gpu` — build for ARM targets and are meant to be embedded:
the host app owns the window, the surface and input, and feeds the renderer
a `wgpu` surface/texture plus pointer coordinates (the uGUI interaction API
in `unity-scene` is coordinate-based: `pointer_move` / `pointer_down` /
`pointer_up`). Desktop-only dependencies such as winit live only in the CLI
crate behind its `window` feature, so a mobile build never links them.

Checked in CI (`cargo check --all-features`, no device needed):

| Target | Host | Release profile |
|---|---|---|
| `aarch64-unknown-linux-gnu` (Linux ARM) | Linux x64 (cross) | `release` (fat LTO) |
| `aarch64-linux-android` (Android) | Linux x64 | `release-thin` (thin LTO) |
| `aarch64-pc-windows-msvc` (Windows ARM) | Linux x64 | `release-thin` (thin LTO) |
| `aarch64-apple-ios` (iOS) | macOS | `release-thin` (thin LTO) |

ARM builds use thin LTO via the `release-thin` profile, except Linux ARM,
which cross-builds from an x64 host and keeps fat LTO. Existing x64
profiles are unchanged. Fallbacks (adapter, backend or provider) always
warn on stderr; stdout is left to the host.

### VR headset as an external display (Android)

A DP-input VR headset plugged into an Android phone (USB-C DisplayPort Alt
Mode) enumerates, without root, as an ordinary external display: the host
app owns a surface on it and can draw into that surface. Rootless Android
does not provide a VR direct mode — lens distortion, reprojection and
tracking need an OpenXR runtime for that headset, when one exists.

`unity-render-gpu` (the `vr` feature) models both paths:
`select_vr_display_mode` takes a host `VrRuntimeProbe`; with a runtime the
host submits per-eye swapchain textures through OpenXR (drawn with
`Renderer::draw_into`), and without one it falls back — always warning on
stderr — to `Renderer::draw_stereo_side_by_side`, which draws both eyes
side by side straight into the external display's surface texture.
Distortion correction on that path is the host's later stage
(`DistortionCorrection::HostProvided`) or absent. Desktop VR behaviour
(explicit `--vr <DEVICE>`, never auto-entered) is unchanged.

## Using it

```sh
# Open a window and orbit the avatar.
cargo run --release -p unity-toolkit-cli -- render path/to/avatar.vrca

# Draw one frame to a PNG, headless, no GPU needed.
cargo run --release -p unity-toolkit-cli -- render --png out.png --size 1920x1080 path/to/avatar.vrca

# Play the arena game; same seed builds the same arena.
cargo run --release -p unity-render-game -- --seed 7

# One posed frame of the game to a PNG, headless.
cargo run --release -p unity-render-game -- --render-png out.png --time 2.0
```

## Distribution: one executable

The shipped form is a single executable file. Everything except GPU/NPU
(and window-system) libraries is bundled into it; those are loaded from the
host at runtime — Vulkan/OpenGL drivers, `libcuda`, rocBLAS/HIP, DirectML,
Core ML, Wayland/X11 — and are never shipped alongside. When such a library
is absent, the provider declines and the fallback is warned about on stderr.

- **Linux (musl)**: `x86_64-unknown-linux-musl` / `aarch64-unknown-linux-musl`
  with static CRT (`.cargo/config.toml`): one self-contained file, no libc
  and no ELF interpreter. Caveat: a fully static musl binary cannot
  `dlopen()` the host's glibc-linked GPU drivers, so on a glibc system this
  build runs its CPU/headless paths and GPU providers decline with a stderr
  warning. For host-GPU rendering on glibc systems use the
  `*-unknown-linux-gnu` build, which bundles everything except glibc and the
  GPU/window system libraries.
- **Windows**: MSVC runtime linked statically (`+crt-static`, x86_64 and
  aarch64), so the single `.exe` needs no Visual C++ redistributable.
  DirectML/D3D12 and the NVIDIA driver library are loaded dynamically.
- **macOS**: one executable; only Apple system frameworks (Metal, Core ML)
  are dynamic, as the OS requires.

## Relationship to the other repos

- [unity-asset](https://github.com/NaeCqde/unity-asset) is the general-purpose Unity reader and
  writer this renderer is built on. It reads bundles, scenes and projects and writes `.vrca` and
  `.unitypackage`. This repo only draws what it reads.
- [vrchat-toolkit](https://github.com/NaeCqde/vrchat-toolkit) is the VRChat-specific toolkit whose
  `view` command this rebuilds. Its `view` will call into this crate once it is done.