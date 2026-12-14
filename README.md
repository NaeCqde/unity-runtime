# unity-runtime

Unity系プロジェクトの統合リポジトリ。

- `unity-asset/` — Unity形式の解析（旧 unity-asset リポジトリ）
- `unity-render/` — 評価・描画（旧 unity-render リポジトリ）

クレート名は統合前と同一。旧リポジトリは履歴参照用に残す。

## ログとフォールバック

- ログ・警告は stderr へ出す。stdout は通常出力用に保つ。
- フォールバック（使えないチップ・経路からの代替実行など）になったときは、必ず stderr に警告を出す。無言で落とさない。
