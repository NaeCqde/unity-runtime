# 変更履歴

## 次の版

- SMOL-V デコーダを足した: `unity-asset-codec` の `smolv`(符号化版 1 と、Unity 2017-2020 の 2016-08-31 規則を含む版 0 の両規則。版 0 はヘッダで判別できないので両方試し、宣言サイズちょうどに解けて SPIR-V モジュールとして歩け、全 id が bound 内に収まる方だけを採る)。`Shader::extracted_programs_from_bytes` は SMOL-V プログラムを SPIR-V に解いて `BytecodeKind::SpirV` として供給するので、Vulkan バンドルでも本物経路がそのまま使える(以前は未分類だった)

- Shader の player 形式を実バンドルに合わせて読めるようにした: `m_PlayerSubPrograms`(プラットフォーム別グループを平坦化、`SubProgramInfo::is_player`)、`m_Platforms` のバイト配列、レンダーステートの実フィールド名(`rtBlend0`/`zTest`/`zWrite`/`culling`/`offsetFactor` 等、定数は名前 `"<noninit>"`)、タグの `m_Tags.tags`。プログラム抽出はセグメント先頭の sub-blob 表(個数+(offset,length) の三つ組でセグメントを敷き詰める)を解釈し、`ExtractedProgram::blob_index` に `m_BlobIndex` に対応する sub-blob 番号を入れる(パラメータ blob とプログラム blob が混在する)。プログラム表の探索は `m_ParsedForm` の後ろにある実レイアウトに合わせ、4 バイト刻みで本文全体を走査する

- Shader パスのレンダーステートの型付き読み取りを足した(`PassInfo::render_state` / `tag`): `m_RtBlend[0]`(blend op・src/dst・alpha 側・color mask)、`m_ZTest`、`m_ZWrite`、`m_Culling`、`m_Offset`、`m_AlphaToMask`、タグ。動的な `[ _Property ]` 値と `m_ZWrite` の `-1`(既定)は定数として読まず `None` にする。ステンシルは raw に残る

- Shader のコンパイル済みプログラム抽出を足した: `unity-asset-codec` に `spirv`(生 SPIR-V モジュールの特定と正確な切り出し)、`unity-asset-model` の `Shader::extracted_programs_from_bytes` / `spirv_programs_from_bytes`(プラットフォーム行・セグメント単位で SPIR-V / DXBC / ソーステキスト / 未分類に分類。SMOL-V 符号化された Vulkan プログラムは未分類として残る)と、サブシェーダ/パス/キーワードバリアントの型付き読み取り(`SubShader::passes`、`PassInfo`、`SubProgramInfo`。未モデル化フィールドは raw に保持)+マテリアルの有効キーワードに対応するバリアント選択(`select_variant`)

- `unity-asset-model` に `LODGroup`(205)/`LineRenderer`(120)/`TrailRenderer`(96)/`SpriteRenderer`(212) の型付きクラスと、共有の `AnimationCurve`/`Gradient`(`classes::curves`、評価付き)と line/trail 共通の `m_Parameters`(`classes::ribbon`)を足した。欠けた任意フィールドは既定値で読み、未モデル化フィールドは residual に残る

- VRChat 専用だった `crates/unity-asset-vrc` を `vrchat-toolkit` の `crates/vrchat-toolkit-vrc` に移した(`unity-asset` に VRChat 専用コードを入れない方針)。ワークスペースの `members` から外し、README のクレート一覧からも消した。中身は変えていない

- `unity-asset retarget --to 6000.0` と `unity-asset retarget check --at 6000.0` を足した。選べる変換先は `2019.4`、`2022.3`、`6000.0` だけで、6000.0 は 2022.3 からの 1 段だけ(2019.4 からは拒否)。判定は変換元と変換先の組(`Step::Up` / `Down` / `Up6` / `Down6`)で持つようにした
- 実物の Unity 6 バンドル(200.2 MiB の `.vrca`、UnityFS v8、ヘッダ `6000.0.67f1-DWR`、42 クラス、5143 オブジェクト)から型ツリーを 20 クラス取り出し、`crates/unity-asset-retarget/data/trees/6000/*.bin` に置いた。取り出しは `examples/gen_trees6.rs`。そのバンドルの SerializedFile は `2022.3.22f1` の編集機が書いたものだったので、値の変化は測れず、6000.0 への変換では `unityVersion` とコンテナのヘッダ、型ツリーだけを書き換え、値をそのまま持ち越す
- `retarget check` は、解析できたクラスを「一致 / 変換で直せる / 不明」に分けて数と名前を出すようにした。ツリーを測っていないクラス(`MonoBehaviour` などのスクリプト型)は不明として名指しし、変換はそのオブジェクトのバイトを警告 1 行付きでそのまま残す(黙って通さない)
- 実物の Unity 6 バンドルからオブジェクトと資源ノードを落としたメタデータだけのフィクスチャ(106 KiB)を `crates/unity-asset-io/tests/data/unity6-hana-types.vrca` に置いた。SerializedFile version 22 のヘッダ、42 個の型ツリー(`Hash128` + 長さ付きツリー)、書き戻しのバイト一致を確かめる。作り直しは `examples/make_unity6_fixture.rs`。200 MiB の元ファイルはリポジトリに入れない
- ブロック表を圧縮しても小さくならないときの扱いを呼び手が選べるようにした(`WriteOptions::stored_table`)。既定の `StoredTable::Allow` は生のまま(フラグの 0 番ビット)書き、大きくなることはないしエラーにもならない。`StoredTable::Never` は圧縮したバイトをそのまま書き、大きくなったらエラーにする。stored の表を拒む相手( VRChat のアップロードスキャンは拒む) は `Never` を指定する。以前は VRChat の都合が `unity-asset-io` の既定動作として埋め込まれていた
- 低レベルのオブジェクト操作を足した(`unity-asset-io` の `bundle_low`): `iter_objects`(全オブジェクトを (file, entry) で列挙)、`object_refs`、`object_entry`、`read_object`、`class_of`、`name_of`、`objects_named`(名前で探す)、`rename_object`(`m_Name` を書き換える)、`references_of`(そのオブジェクトを指しているオブジェクト)、`pointers_of`(そのオブジェクトが持つ PPtr)。削除や付け替えの前に「誰が指しているか」を見るためのもの
- `unity-asset bundle delete <IN> --path-id <ID>...` を足した。行を消す前に全オブジェクトを型ツリーで読み、消すオブジェクトを指す PPtr を `m_FileID = 0` / `m_PathID = 0` に書き換える(Unity の「無し」の書き方)。参照を持っていたオブジェクトだけを書き戻すので、他のオブジェクトのバイトは変わらない。消したオブジェクトの行と本文は落とすが、`.resS` は削らない
- 書き込む値を `--replace FILE_ID,PATH_ID` で変えられる(既定は `0,0`)。ライブラリ側は `Bundle::delete_objects_with(targets, Option<Replacement>)`
- 低レベル API を足した。`Bundle::delete_matching(replacement, |&Object { file, path_id, class, name }| bool)` は消す前に対象を自分で選ぶ(クラス名と `m_Name` を見られる)。`Bundle::rewrite_references(targets, replacement, |&Reference { holder, path }| bool)` は PPtr を書き換える前に、持っているオブジェクトとフィールドのパス(`m_Materials[0]` など)を見て判断できる

- `unity-asset bundle write` に `--preset`(LZMA の 0〜9)と `--block-size`(ブロックの展開後バイト数)を足した。125 MB の展開ストリームで測ると、preset 6 は 11.3 秒・36.84 MB、5 は 3.9 秒・36.93 MB、3 は 1.8 秒・38.54 MB
- LZMA の既定を `preset 3`、ブロックの既定を「1 ブロック(全ストリーム)」にした。306 MB の展開ストリーム(92.3 MB の束)で 20.0 秒・96.9 MB。128 KiB に割ると 6.3 秒だが 103.4 MB に膨らむ
- VRChat のセキュリティスキャンは **1 ブロックの束しか通さない**。同じアバターの中身を 1 ブロックで上げると `passed`、128 KiB × 2381 ブロックで上げると `failed` になった(2026-12-06 に実機で確認)。VRChat に上げる束は `--block-size 0`(既定)で書く
- 圧縮しても小さくならないブロックは、LZMA でもそのまま格納して `None` のフラグを付けるようにした。以前は LZ4 だけがそうしていて、LZMA は無駄に時間を使ってファイルを膨らませていた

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
