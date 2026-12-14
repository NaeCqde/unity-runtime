# 対応表のデータ

このディレクトリはリポジトリ直下の `data/` で、`unity-asset-restore` が `include_str!` で読み込みます。

- `script-map.json` — スクリプト型名 → `{guid, fileID}`(35 件、Unity 一般)
- `shader-map.json` — シェーダ名 → `{guid, fileID}`(299 件、Unity 一般)

**VRChat 固有の行はここに置きません。** VRChat SDK のスクリプト(37 件)と `VRChat/*` のシェーダ(17 件)は
`vrchat-toolkit` の `data/` にあり、`vrchat-toolkit-restore` がこの表に重ねます(同じ名前は後から重ねた方が勝つ)。
出典・実測手順も `vrchat-toolkit/data/README.md` にあります。`unity-toolkit asset` はこのディレクトリの 2 つだけを
見るので、`.vrca` を `unity-toolkit asset package` で戻すと VRChat の `m_Script` と `VRChat/*` のシェーダは
未解決として報告されます。

形式は `{"<名前>": {"guid": "<32 桁>", "fileID": <int>}}`(`RefMap::from_json`、
`crates/unity-asset-restore/src/maps.rs`)。省略時の `fileID` はシェーダが 4800000、スクリプトが 11500000。

リンカは `<assembly>:<namespace>.<class>`、`<assembly 名 - ".dll">:<namespace>.<class>`、
`<namespace>.<class>`、`<class>` の順に引きます(`crates/unity-asset-restore/src/link.rs`)。

---

# `shader-map.json`

`unity-toolkit asset package <BUNDLE>` と `vrchat package <BUNDLE>` が既定で読む、シェーダ名 → `{guid, fileID}` の対応表(リポジトリ直下 `data/shader-map.json`)。上書きしたいときは `--shader-map` で渡す。

`shader-map.json` は**トップレベルが「シェーダ名 → オブジェクト」だけ**の JSON。`RefMap::from_json`
（`crates/unity-asset-restore/src/maps.rs`）はトップレベルの全キーを名前として読むので、コメント用の
`_meta` 等を足すと読めなくなる。出典はこのファイルに書く。

形式（読み取り側の綴りに合わせる）:

```json
{
  "lilToon": {"guid": "df12117ecd77c31469c224178886498e", "fileID": 4800000}
}
```

## 出典

| 範囲 | 件数 | 出典 |
|---|---|---|
| Unity 組み込み | 201 | 実測: Unity 6000.0.67f1 / Windows `C:\Users\qwo\u6proj` で `ShaderUtil.GetAllShaderInfo()` の全シェーダを `Material` に割り当てて `.mat` を保存し、その YAML の `m_Shader: {fileID: N, guid: G}` をそのまま読んだ |
| lilToon（`Assets/lilToon/Shader/*.shader`、65 件） | 65 | https://github.com/lilxyzw/lilToon （`Assets/lilToon/Shader/<file>.shader.meta` の `guid:` と `.shader` 先頭の `Shader "<name>"`） |
| lilToon の別名 2 件（`lilToonMulti`, `lilToonFakeShadow`） | 2 | 同上。バンドルが報告した名前 `lilToonMulti` / `lilToonFakeShadow` は上記 65 件の `_lil/lilToonMulti` / `_lil/[Optional] lilToonFakeShadow` と同じファイル（`ltsmulti.shader` / `lts_fakeshadow.shader`）を指す別名 |
| Poiyomi Toon 10.0（`_PoiyomiShaders/Shaders/10.0/Toon/*.shader`） | 11 | https://github.com/poiyomi/PoiyomiToonShader （`_PoiyomiShaders/Shaders/10.0/Toon/<file>.shader.meta` の `guid:` と `.shader` 先頭の `Shader "<name>"`） |
| Poiyomi 9.3（`.poiyomi/Old Versions/9.3/*.shader`） | 7 | https://github.com/poiyomi/PoiyomiToonShader （同上。10.0 とは別 GUID なので別名で載せている） |
| Poiyomi の同梱物（`.poiyomi/Old Versions/Extras/*` 2 件、`.poiyomi/Extras/Poiyomi Fake Shadow`、`Hidden/Poi/*` 3 件） | 6 | https://github.com/poiyomi/PoiyomiToonShader |
| BOOTH で買ったアセットの `.unitypackage` | 5 | `/Volumes/D/assets/booth` の 60 パッケージを `tar -xzf` で展開し、`<guid>/pathname` が `.shader` のものについて `<guid>/asset` 先頭の `Shader "<name>"` と `<guid>/asset.meta` の `guid:` を突き合わせた（2026-12-05）。内訳: `RedNightWorks/NadeShadow`、`RedNightWorks/NadeSphere`、`SuperNekoya/OpenLitRKS`、Poiyomi のロック済み `Hidden/Locked/.poiyomi/Poiyomi Toon World/<hash>`、`.../Poiyomi Toon Outline Early/<hash>` |

- 組み込みシェーダは `guid` が `0000000000000000f000000000000000`（195 件）と
  `0000000000000000e000000000000000`（6 件: `GUI/Text Shader`, `Hidden/FrameDebuggerRenderTargetDisplay`,
  `Hidden/Internal-Colored`, `Hidden/Internal-Loading`, `Hidden/InternalClear`, `Hidden/InternalErrorShader`）。
  `fileID` はシェーダごとに数値が違う（例 `Standard` = 46, `Mobile/Particles/Additive` = 10720,
  `Particles/Standard Unlit` = 211）ので、必ずこの表の値を使う。
- lilToon / Poiyomi の `fileID` は 4800000（`.shader` の本体オブジェクト）。lilToon は 65 件すべてを
  Unity 6000.0.67f1 に実際に取り込んで `Material` を作らせ、`.mat` の YAML から読んだ値が 4800000 で
  あったこと、および `guid` が上流リポジトリの `.meta` と 1 件も違わないことを確認済み。Poiyomi は
  取り込まずに `.meta` の `guid` と、この実測で確定した `.shader` の `fileID` を使っている。
- lilToon の `guid` はタグ `1.5.0`〜`2.4.1` と `ltsmulti.shader` の初回コミット
  `5d5db73483b929269a773d5da228076e1ffd312f`（2021-10-03）で同一だった。別名 2 件はこの同一性に基づく。
- Poiyomi は 10.0 と 9.3 の両方を入れた。9.3 は名前が `.poiyomi/Old Versions/9.3/Poiyomi Toon` で
  guid も別（`9444ce77bf4418748b1e8591b9d97f85`）なので、同名衝突は起きない。

## 入れていないもの

- `RedNightWorks/NadeShadow`, `SuperNekoya/OpenLitRKS`: 2026-12-03 時点では公開 `.meta` が無いため
  入れていなかったが、**2026-12-05 に手元の BOOTH アセットの `.unitypackage` から GUID を採って追加した**
  （`NadeSphere` と Poiyomi のロック済み 2 件も同じ回で入れた）。
- `Universal Render Pipeline/Lit`: 測定に使ったプロジェクト（Built-in RP、VRChat SDK 無し）に
  入っていないため `Shader.Find` が `null` を返した。値は載せていない（未測定）。

## 検証（参照バンドルでの未解決シェーダ）

`SioPCFT-baseline.vrca`（`/Volumes/D/work/meshprotect-captures/baseline-siopcft-20261201-1711/`）を
`--shader-map` 付きで書き出したときの `unresolved.missingShader`:

| 表 | 未解決シェーダ名 | 内訳 |
|---|---|---|
| 279 件（VRChat モバイル系と Poiyomi 9.3 を入れる前） | 11 | Poiyomi 9.3 / VRChat モバイル / スプライト / NadeShadow / OpenLitRKS |
| **311 件（2026-12-03 の追加後）** | **2** | `RedNightWorks/NadeShadow`, `SuperNekoya/OpenLitRKS`（公開 `.meta` が無い 2 件） |
| **316 件（2026-12-05 の BOOTH 追加後）** | **0** | — （`vrchat package` の出力が `unresolved: 0 missing shaders, 0 unresolved scripts`） |
| 299 件（ここから `VRChat/*` の 17 件を `vrchat-toolkit` へ移した後。`unity-toolkit asset package` 単体） | 17 | すべて `VRChat/*`。`vrchat package` は `vrchat-restore` が VRChat の表を重ねるので 0 に戻る |

## 再現手順

1. Unity 6000.0.67f1 のプロジェクトを用意し、`Assets/Editor/Probe.cs` で
   `ShaderUtil.GetAllShaderInfo()` の各名前に `Shader.Find` → `Material` → `AssetDatabase.CreateAsset`
   し、保存された `.mat` の `m_Shader:` 行を正規表現で読む（`-batchmode -quit -executeMethod Probe.Run`）。
2. lilToon は `git archive`／tarball の `Assets/lilToon` を `Assets/` に置いて同じことをする。
3. Poiyomi はシェーダ本体が数 MB あるので、`.shader.meta` の `guid:` と `.shader` 先頭の
   `Shader "<name>"` 行だけを読む。
