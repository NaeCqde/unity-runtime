# 変更履歴

## 未リリース

- 対応表を `crates/unity-restore/data/` からリポジトリ直下の `data/` へ移した(`shader-map.json` 316→299 件、`script-map.json` 72→35 件)
- VRChat 固有の行(`VRChat/*` のシェーダ 17 件、VRChat SDK のスクリプト 37 件)は `vrchat-rs` の `data/` へ移し、`unity-restore` からは外した。`vrchat` CLI は `vrchat-restore` が重ねて読む


最新リリースの変更点です。リリースのたびにこのファイルを書き直すので、過去の履歴は積みません。

## 追加
- `unity-restore`(旧 `unity-export`)を `vrchat-rs` から移しました。バンドルを `.unitypackage` に戻すクレートで、API は feature `export` の後ろ(既定は無効)にあります。
- `unity-rig` を `vrchat-rs` から移しました。
- `unity package` を追加しました。`unity-restore` を `features = ["export"]` で読み、`--assets-dir` を付けるとプロジェクトツリー(`Assets/...` と `.meta`)も書きます。
- テキストアセット(`.unity` `.prefab` `.asset` `.mat` `.anim` ほか)を第一級の入力として扱う `unity-asset` を追加しました。
- `unity get` / `unity paths` / `unity set` を追加し、1 つの文書の 1 つのフィールドを読み書きできるようにしました。
- `unity diff` を追加しました。2 つのアセットを文書ごと・値単位で比べ、違いがあれば終了コード 1 を返します。
- バンドルの書き出し(`unity bundle write`、`unity bundle roundtrip`)と、SerializedFile・UnityFS の書き手を追加しました。
- `.unitypackage` の読み書き(`unity-package`)を追加しました。

## 変更
- 文書を書き戻すときも Unity の字面を保つようにしました。編集した文書だけを書き直し、ほかの文書は読んだバイト列のまま書き戻します。
- `unity-textures` を workspace に取り込みました。テクスチャのデコーダが単体のクレートになりました。
- サンプルバンドルが無い環境では、そのテストを飛ばすようにしました。

## CI
- GitHub Actions を新設しました。テスト、4 プラットフォームのビルドとリリース、週次のセキュリティ保守を回します。
- macOS のバイナリは自己署名で配布します。
