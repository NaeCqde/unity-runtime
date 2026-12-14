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
