# 変更履歴

## v0.3.1 (2026-12-06)

- リリースのマトリクスに `Linux-aarch64`(`ubuntu-24.04-arm`)を足した。v0.3.0 までは 3 つだけ配布していて、aarch64 のバイナリが欠けていた

## v0.3.0 (2026-12-06)

- `Bundle::packed_block(i)` と `Bundle::block_bytes(i)` を足した。圧縮されたブロックを、読み込んだときのまま 1 つずつ取り出せる(書き戻しで、中身の変わらないブロックを圧縮し直さないため)

- `unity-asset-codec` の `Mesh` に `from_bytes` を追加した。タイプツリーを持たないバンドル(VRChat へのアップロードなど)でも、Unity が書く固定の並びを辿って頂点ストリームとインデックスを取り出せる
- `unity-asset-io` が、長さ 0 の圧縮ブロックを展開結果も 0 バイトなら通すようにした。圧縮フラグの付いた空のノード(`.resS` など)を持つバンドルを開いても失敗しない
- `Edit::value` の説明に、値の書き戻しは再シリアライズなので解析で落ちた項目があるとバイトが変わりうること、バイトを保ちたいときは `Edit::bytes` を使うことを書いた
- `Bundle::from_bytes_unparsed` / `from_vec_unparsed` を追加した。コンテナ(ヘッダ、ブロック表、ノード)だけを読み、SerializedFile は解析しない。ライブラリが解析できない SerializedFile を含むバンドルも開ける。`to_bytes` は解析しなかったノードを元のバイト列のまま書き戻す
- `--out` を省いたときの既定を `output.*` に揃えた:`package` は `output.unitypackage`、`map` と `objects`/`extract`/`textures`/`meshes` は `output/`。`--assets-dir` だけを書くと `output` になる
- `unity-asset map` を追加した。フォルダ(エディタで開いている `Assets`)、`.unitypackage`、`.zip` から `shader-map.json` と `script-map.json` を作る。`--out data` で同梱の表を作り直せる(表の書式は今の `data/` と同じ 1 行 1 件)
- 実行ファイル名をリポジトリ名に合わせ、`unity` から `unity-asset` にした。CI とリリースのアセット名も `unity-asset-<platform>` になった
- 対応表を `crates/unity-asset-restore/data/` からリポジトリ直下の `data/` へ移した(`shader-map.json` 316→299 件、`script-map.json` 72→35 件)
- VRChat 固有の行(`VRChat/*` のシェーダ 17 件、VRChat SDK のスクリプト 37 件)は `vrchat-toolkit` の `data/` へ移し、`unity-asset-restore` からは外した。`vrchat-toolkit` の CLI は `vrchat-toolkit-restore` が重ねて読む
- リポジトリ名の変更(`unity-rs` → `unity-asset`)を文書と CI に反映した。CI の成果物の名前をリリースのアセット名に揃えた


最新リリースの変更点です。リリースのたびにこのファイルを書き直すので、過去の履歴は積みません。

## 追加
- `unity-asset-restore`(旧 `unity-export`)を `vrchat-toolkit` から移しました。バンドルを `.unitypackage` に戻すクレートで、API は feature `export` の後ろ(既定は無効)にあります。
- `unity-asset-rig` を `vrchat-toolkit` から移しました。
- `unity-asset package` を追加しました。`unity-asset-restore` を `features = ["export"]` で読み、`--assets-dir` を付けるとプロジェクトツリー(`Assets/...` と `.meta`)も書きます。
- テキストアセット(`.unity` `.prefab` `.asset` `.mat` `.anim` ほか)を第一級の入力として扱う `unity-asset` を追加しました。
- `unity-asset get` / `unity-asset paths` / `unity-asset set` を追加し、1 つの文書の 1 つのフィールドを読み書きできるようにしました。
- `unity-asset diff` を追加しました。2 つのアセットを文書ごと・値単位で比べ、違いがあれば終了コード 1 を返します。
- バンドルの書き出し(`unity-asset bundle write`、`unity-asset bundle roundtrip`)と、SerializedFile・UnityFS の書き手を追加しました。
- `.unitypackage` の読み書き(`unity-asset-package`)を追加しました。

## 変更
- 文書を書き戻すときも Unity の字面を保つようにしました。編集した文書だけを書き直し、ほかの文書は読んだバイト列のまま書き戻します。
- `unity-asset-textures` を workspace に取り込みました。テクスチャのデコーダが単体のクレートになりました。
- サンプルバンドルが無い環境では、そのテストを飛ばすようにしました。

## CI
- GitHub Actions を新設しました。テスト、4 プラットフォームのビルドとリリース、週次のセキュリティ保守を回します。
- macOS のバイナリは自己署名で配布します。
