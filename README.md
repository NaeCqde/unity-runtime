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

Three crates, so the GPU-free parts stay testable without a GPU:

- **`unity-render-core`** — the render-scene data model and everything that fills it: the loaders
  for each input format, the animation-clip evaluation, the bone skinning maths and the orbit
  camera. No GPU, no window; it runs and is tested anywhere.
- **`unity-render-gpu`** — the wgpu renderer: a pipeline that draws a render scene with textures,
  bone skinning, animation and lighting, to a window surface or to an offscreen PNG. It prefers a
  hardware adapter and falls back to a CPU software adapter (Mesa's lavapipe, or SwiftShader), so it
  also runs with the integrated graphics disabled or on a headless machine.
- **`unity-render-cli`** — the `unity-render` binary: load an input, open a window, or write one
  frame to a PNG with `--png`.
- **`unity-render-game`** — the `orb-runner` binary: a third-person arena game on top of the
  renderer. A procedural arena of static decor plus uniquely-identified dynamic meshes (orbs,
  chasers, player) that the match moves every frame through `GpuScene::set_static_instance_model`
  and `set_skinned_model`; WASD/drag/wheel/jump input, a seven-segment HUD drawn through the custom
  UI layer, and an offscreen `--render-png` mode. Pass `--avatar path.vrca` to replace the capsule
  body with an animated avatar at skinned ordinal 0.

## Using it

```sh
# Open a window and orbit the avatar.
cargo run --release -- path/to/avatar.vrca

# Draw one frame to a PNG, headless, no GPU needed.
cargo run --release -- --png out.png --size 1920x1080 path/to/avatar.vrca

# Play the arena game; same seed builds the same arena.
cargo run --release -p unity-render-game -- --seed 7

# One posed frame of the game to a PNG, headless.
cargo run --release -p unity-render-game -- --render-png out.png --time 2.0
```

## Relationship to the other repos

- [unity-asset](https://github.com/NaeCqde/unity-asset) is the general-purpose Unity reader and
  writer this renderer is built on. It reads bundles, scenes and projects and writes `.vrca` and
  `.unitypackage`. This repo only draws what it reads.
- [vrchat-toolkit](https://github.com/NaeCqde/vrchat-toolkit) is the VRChat-specific toolkit whose
  `view` command this rebuilds. Its `view` will call into this crate once it is done.