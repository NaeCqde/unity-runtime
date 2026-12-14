# unity-runtime

[日本語](README.md) | English

A Rust workspace for parsing Unity-format assets, evaluating scenes, and
rendering them.

- `crates/unity-asset*` — Unity-format parsing (see [`docs/unity-asset.en.md`](docs/unity-asset.en.md))
- `crates/unity-render-*`, `crates/unity-scene` — scene evaluation and rendering (see [`docs/unity-render.md`](docs/unity-render.md))
- `crates/unity-toolkit/` — the CLI; the binary is `unity-toolkit`
- `data/` — lookup tables read by `unity-asset-restore`

## Commands

```sh
unity-toolkit render <INPUT>... [--png <OUT>] [--backend <FEATURE>=<CHIP>] [--vr <DEVICE>] ...
unity-toolkit asset <SUBCOMMAND> ...   # info / ls / extract / package / bundle write / ...
```

- `render` carries all rendering options and features.
- `asset` carries all asset-parsing subcommands and options (including the
  `--json` / `--as` global flags). It sits behind the `asset` feature
  (on by default) and can be dropped for a smaller render-only build.
- The embeddable library (window loop) lives in the same crate as
  `unity_toolkit`.

## Output contract

The contract for use from other programs: human-readable lines and
machine-readable data go to separate streams.

| stream | contents |
|---|---|
| stdout | data only: one JSON document with `--json`, or the generated file itself with `asset --out -` |
| stderr | every human-readable line (progress, warnings, logs, help, `error: …`), also with `--json` |

- `--json` may go anywhere (`unity-toolkit --json render …` and
  `unity-toolkit render … --json` are the same). On success stdout is one
  JSON document (keys sorted, same input gives the same bytes).
  Commands that do not terminate emit one object per line (NDJSON).
- `--json` cannot be combined with writing file contents to stdout
  (`--out -`, `--png -`, etc.); that is a usage error.
- On failure with `--json`, stdout is only `{"error":"please read stderr"}`
  and stderr carries one `{"error":{"message":…,"kind":…,"command":…}}`
  object (`hint` only when there is something to say). Without `--json`,
  stdout stays empty and stderr carries `error: …`.
- `asset` input paths accept `-` for stdin, descriptors such as
  `/dev/fd/3`, and named pipes (FIFOs). `--out <path>` can also write to
  a FIFO or descriptor.

| code | meaning |
|---|---|
| 0 | success |
| 1 | the operation itself failed |
| 2 | usage error (missing argument, incompatible options) |
| 3 | input cannot be read or interpreted |
| 4 | a file could not be read or written |
| 5 | internal error |

stdout is data only; read stderr for everything a human reads; on failure
stdout is `{"error":"please read stderr"}`.

## Logging and fallback

- Logs and warnings go to stderr; stdout is kept for normal output.
- Whenever a fallback happens (substituting for an unusable chip or path),
  a warning is always written to stderr. Nothing is dropped silently.

## Multi-view output (feature `multi-view`, off by default)

A generic mechanism for holding any number of viewpoints and destinations
(`unity-render-gpu::multi_view`). Showing different images on the desktop
and an HMD, and streaming a fixed camera's frames to a sink (`FrameSink`)
for the host to save, are both instances of it. Saving itself is not
implemented; only the outlet that receives frames is provided.

- One output by default; multiple outputs are an explicit opt-in via
  `MultiViewConfig::multiple()`
- Resolution and quality tier are selectable per view (low-resolution
  preview on the desktop, high quality on the HMD, a different resolution
  for a fixed camera, and so on)
- Fallbacks (extra output not enabled, invalid size, no destination, etc.)
  warn on stderr
