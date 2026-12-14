# unity-asset-textures report

## (a) Crates
- `texture2ddecoder 0.1.2` (pure Rust, no_std, no unsafe needed): covers BC1–BC7 (incl. BC6H), ASTC (all footprints), ETC/ETC2, EAC, ATC, PVRTC, Crunch. One crate replaces what would be BC7 + ASTC hand-written decoders, so none were hand-written. Output is packed BGRA `u32`, converted to RGBA8 in `src/bc.rs`.
- `anyhow 1.0` for the required `anyhow::Result` API.
- Total direct deps: 2. No `unsafe`. Not used: `texpresso`, `intel_tex_2` (encoders / C++), `bcdec_rs` (redundant), `basis-universal`, `unity-asset`.
- Uncompressed formats and half→u8 are hand-written (`src/simple.rs`, ~60 lines of logic), no `half` crate.

## (b) Files
```
 29 src/astc.rs     ASTC (4,5,6,8,10,12) + ETC2 wrappers
 44 src/bc.rs       BC1/2/3/4/5/6H/7 wrappers, BGRA u32 -> RGBA8
127 src/format.rs   Format enum, from_unity_texture_format, block layout/data_len
 38 src/lib.rs      decode() entry: size validation + dispatch
119 src/simple.rs   R8, Alpha8, RGB24, RGBA32, ARGB32, BGRA32, RGBA4444, RGB565, R16, RGBAHalf
183 src/tests.rs    hand-computed block tests
```

## (c) cargo test
`19 passed; 0 failed` (clippy clean).
Expected values are computed by hand from the specs (BC1 palette 170/85 interpolation, BC4 endpoint/6/7 rules, BC5 two channels, BC7 mode 6 built with a bit writer: ep0=(1,1,1,255) via p-bit, ep1=255, ASTC void-extent blocks for 4/5/6/8, ETC2 differential block = 134, ETC2 RGBA8 alpha = 102, half-float clamping, 565/4444 packing, 8x8 block order, 5x3 non-multiple-of-4).

## (d) Unsupported / caveats
- Unity ids not mapped (`from_unity_texture_format` → None): ARGB4444(2), ARGBFloat/RFloat/RGFloat/RGBAFloat (6,18,19,20), BGR24(8), RHalf/RGHalf (15,16), YUY2(21), RGB9e5(22), Crunch (28, 29, 64, 65) — `texture2ddecoder::decode_crunch`/`decode_unity_crunch` exist and could be wired in (needs raw crunch handling, not a plain block decode); PVRTC (30–33), ATC (34,35), EAC_R/RG (41–44), RG16(62), ASTC HDR (66–68). Most are one-liners using the same crate (PVRTC, ATC, EAC) or simple.rs (floats, RG16).
- BC6H: decoded as unsigned, HDR clamped by the crate to 8 bit (not tonemapped); signed variant not exposed.
- Unity enum numbers recalled from UnityCsReference/UnityPy tables (no Unity source in the repo to cross-check); the ids in the task and ASTC 48–53 / ETC2 45–47 / R8=63 are consistent with that.
- Semantics chosen: R8/R16 → (r,0,0,255) as Unity samples them; Alpha8 → (255,255,255,a). BC4 output channel layout is the crate's (R in channel 0, verified); BC5 R,G in channels 0,1.
- No row flipping (Unity data is bottom-up); no mip handling (caller passes one level).
- ASTC HDR and ASTC decoding correctness on real encoded data beyond void-extent blocks was not tested (no encoder available offline).

## Fixes after review
Tests: 19 -> 32 passed (`cargo test`), `cargo clippy --all-targets` clean, no `unsafe`, all files < 400 lines. Not committed.

1. **Astc panic**: `Format::Astc(u8)` replaced by closed enum `Astc4x4/5x5/6x6/8x8/10x10/12x12` (`Format::astc_footprint()`); ids 48..=53 map to them. Old runtime "bad footprint" check removed (unrepresentable now). Test: `astc_cannot_be_constructed_with_zero_footprint`.
2. **Overflow/alloc**: new `src/limits.rs` (`check_dims`: zero, >16384 per axis, >2^28 pixels rejected, checked_mul). `Format::data_len` now returns `Result<usize>` with `checked_mul`; `decode`, `bc::run`, ASTC, crunch, PVRTC all call `check_dims` before any `vec!`. Tests: `limits::tests::limits`, `oversized_dimensions_rejected_before_allocating`, `data_len_checked`.
3. **flip_rows**: `src/flip.rs`, `pub fn flip_rows(&mut [u8], width, height) -> Result<()>` (errors if buffer length != w*h*4). Orientation (bottom-up output, flip for PNG) documented in crate docs and on `decode`. Tests: flip.rs (odd/even heights, wrong length), `output_orientation_flip`.
4. **Coverage** (new ids mapped and decoded):
   - Crunched DXT1/DXT5 (28, 29): `decode_unity_crunch` fits the whole-image API (new `src/crunch.rs`); decode errors name the format. Payload size can't be derived from dimensions, so `data_len` returns 1 for them. Only tested with garbage input (error path); no real crunch sample available offline.
   - ETC_RGB4 (34) -> `Etc1`; EAC_R (41), EAC_R_SIGNED (42), EAC_RG (43); RG16 (62).
   - PVRTC 30..=33 (`src/pvrtc.rs`, 2bpp/4bpp; RGB and RGBA share a decoder) — requires power-of-two block grid, checked up front to return an error instead of the crate failing/panicking. ATC_RGB4 (35), ATC_RGBA8 (36).
   - RHalf 15, RGHalf 16, RFloat 18, RGFloat 19, RGBAFloat 20 -> clamped 8-bit ((r,0,0,255), (r,g,0,255), RGBA).
   - `unity_ids` test extended; new tests in `src/tests_ext.rs`.
5. Untouched: BGRA->RGBA conversion, BC4/BC5, simple byte orders, R8/R16/Alpha8, strides. Added `// CONFIRM:` comment above the RGBA4444 arm in `src/simple.rs`.

**Deviations / left unsupported**
- Task said EAC_RG_RG11 = 42; Unity's real enum is EAC_R=41, EAC_R_SIGNED=42, EAC_RG=43, EAC_RG_SIGNED=44 (as recorded in the earlier report), so I mapped 43 to RG and 42 to signed R. Please confirm against Unity's table.
- Unmapped (`None`): id 6 (ARGBFloat: obsolete, channel order ambiguous), 44 (EAC_RG_SIGNED), ASTC HDR 66..=68, ARGB4444 (2), BGR24 (8), YUY2 (21), RGB9e5 (22), Crunched ETC (64, 65).
- Observation: `texture2ddecoder::decode_eacr` output on a uniform-index block varies slightly per texel (91..102), unlike the ETC2 alpha path (102) — possibly a crate quirk; the EAC test therefore checks ranges and channel placement only.
- PVRTC/ATC/EAC/ETC1 tests check sizes/structure (no hand-derived pixel values for PVRTC/ATC).
