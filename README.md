# unity-runtime

Unity系プロジェクトの統合リポジトリ。

- `unity-asset/` — Unity形式の解析（旧 unity-asset リポジトリ）
- `unity-render/` — 評価・描画（旧 unity-render リポジトリ）
- `crates/unity-toolkit-cli/` — 統合CLI。バイナリ名は `unity-toolkit`

クレート名は統合前と同一（CLIだけ例外：旧 `unity-render-cli` と旧 `unity-asset-cli` は
`unity-toolkit-cli` に統合した）。旧リポジトリは履歴参照用に残す。

## コマンド体系

```sh
unity-toolkit render <INPUT>... [--png <OUT>] [--backend <FEATURE>=<CHIP>] [--vr <DEVICE>] ...
unity-toolkit asset <SUBCOMMAND> ...   # info / ls / extract / package / bundle write / ...
```

- `render` は旧 `unity-render` CLI の全引数・機能をそのまま持つ。
- `asset` は旧 `unity-asset` CLI の全サブコマンド・引数（`--json` / `--as` の
  グローバルフラグ含む）をそのまま持つ。feature `asset`（既定オン）の後ろにあり、
  render だけの小さいビルドでは外せる。
- 埋め込み用ライブラリ（旧 `unity_render_cli` の window ループ）は
  `unity_toolkit_cli` として同じクレートに残る。

## ログとフォールバック

- ログ・警告は stderr へ出す。stdout は通常出力用に保つ。
- フォールバック（使えないチップ・経路からの代替実行など）になったときは、必ず stderr に警告を出す。無言で落とさない。

## マルチビュー出力（feature `multi-view`、既定オフ）

任意の視点・描画先を複数持てる汎用機構（`unity-render-gpu::multi_view`）。
デスクトップとHMDに別映像を出す形も、定点カメラのフレームをシンク
（`FrameSink`）へ流してホスト側で保存する形も、この一例。保存自体は
実装せず、フレームを受け取る出口だけを用意する。

- 基本は1出力のみ。複数出力は `MultiViewConfig::multiple()` の明示オプトイン
- ビューごとに解像度・品質ティアを選べる（デスクトップは低解像度プレビュー、
  HMDは高品質、定点カメラは別解像度、など）
- フォールバック（追加出力の未有効化・不正サイズ・宛先なし等）は stderr に警告
