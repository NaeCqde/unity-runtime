# unity-runtime

[English](README.en.md) | 日本語

Unity 形式のアセット解析、シーン評価、描画を行う Rust ワークスペースです。

- `crates/unity-asset*` — Unity 形式の解析（詳細は [`docs/unity-asset.md`](docs/unity-asset.md)）
- `crates/unity-render-*`、`crates/unity-scene` — シーン評価・描画（詳細は [`docs/unity-render.md`](docs/unity-render.md)）
- `crates/unity-toolkit/` — CLI。バイナリ名は `unity-toolkit`
- `data/` — `unity-asset-restore` が読み込む対応表

## コマンド体系

```sh
unity-toolkit render <INPUT>... [--png <OUT>] [--backend <FEATURE>=<CHIP>] [--vr <DEVICE>] ...
unity-toolkit asset <SUBCOMMAND> ...   # info / ls / extract / package / bundle write / ...
```

- `render` は描画まわりの全引数・機能を持ちます。
- `asset` はアセット解析まわりの全サブコマンド・引数（`--json` / `--as` の
  グローバルフラグ含む）を持ちます。feature `asset`（既定オン）の後ろにあり、
  render だけの小さいビルドでは外せます。
- 埋め込み用ライブラリ（window ループ）は `unity_toolkit` として
  同じクレートにあります。

## Output contract（出力の契約）

ほかのプログラムから使うときの約束。人間が読む行と機械が読むデータを
別の stream に分けます。

| stream | 中身 |
|---|---|
| stdout | データだけ。`--json` なら 1 つの JSON ドキュメント、`asset --out -` なら作ったファイルの中身そのもの |
| stderr | 人が読む行すべて（進捗、警告、ログ、ヘルプ、`error: …`）。`--json` でも同じ |

- `--json` はどこにでも書けます（`unity-toolkit --json render …` と
  `unity-toolkit render … --json` は同じ）。成功時は stdout に 1 つの
  JSON ドキュメント（キーは昇順、同じ入力なら同じバイト列）。
  終わらないコマンドでは 1 行 1 オブジェクト（NDJSON）。
- `--json` と stdout へファイル中身を出す指定（`--out -`、`--png -` 等）は
  同時に使えません（使い方の誤り）。
- 失敗時、`--json` なら stdout は `{"error":"please read stderr"}` だけ、
  stderr に `{"error":{"message":…,"kind":…,"command":…}}` の 1 オブジェクト
  （`hint` は言うことがあるときだけ）。`--json` なしでは stdout は空のまま、
  stderr に `error: …`。
- `asset` の入力パスは `-` で標準入力、`/dev/fd/3` のようなディスクリプタ、
  名前付きパイプ（FIFO）も読めます。`--out <path>` は FIFO やディスクリプタ
  にも書けます。

| code | 意味 |
|---|---|
| 0 | 成功 |
| 1 | その操作自体が失敗した |
| 2 | 使い方の誤り（足りない引数、両立しないオプション） |
| 3 | 入力が読めない・解釈できない |
| 4 | ファイルの読み書きができなかった |
| 5 | 内部の誤り |

stdout is data only; read stderr for everything a human reads; on failure
stdout is `{"error":"please read stderr"}`.

## ログとフォールバック

- ログ・警告は stderr へ出します。stdout は通常出力用に保ちます。
- フォールバック（使えないチップ・経路からの代替実行など）になったときは、
  必ず stderr に警告を出します。無言で落としません。

## マルチビュー出力（feature `multi-view`、既定オフ）

任意の視点・描画先を複数持てる汎用機構（`unity-render-gpu::multi_view`）。
デスクトップと HMD に別映像を出す形も、定点カメラのフレームをシンク
（`FrameSink`）へ流してホスト側で保存する形も、この一例です。保存自体は
実装せず、フレームを受け取る出口だけを用意します。

- 基本は 1 出力のみ。複数出力は `MultiViewConfig::multiple()` の明示オプトイン
- ビューごとに解像度・品質ティアを選べます（デスクトップは低解像度プレビュー、
  HMD は高品質、定点カメラは別解像度、など）
- フォールバック（追加出力の未有効化・不正サイズ・宛先なし等）は stderr に警告
