# unity-rs

[English](README.en.md) | 日本語

UnityPy 相当のライブラリを Rust で作り直したもの。速度と調査のために、Unity のアセットバンドルを高速かつ汎用的に読み込む。段階は **M2c**（M2b の上に `.unitypackage` エクスポート、さらに**書き込みパス**: SerializedFile と UnityFS のライタ、および `bundle write`）: コンテナ + SerializedFile + 型ツリーのリーダ、型付きモデル層（`unity-model`: クラス、シーングラフ、エクスポート）、そして AI が扱いやすい CLI。クラスごとにハードコードされたものは無く、値はバンドルが持つ型ツリーをたどってデコードする。

## 構成

```
Cargo.toml                    ワークスペース（resolver 2、release: lto + codegen-units=1）
crates/unity-io/              ライブラリ（依存: anyhow, lz4_flex 0.14.2, lzma-rust2 0.13, serde_json）
  src/bundle.rs               UnityFSコンテナのリーダ（ヘッダ、blocks info、ブロック、ノード）
  src/compression.rs          ブロックの (展開) 圧縮: none / LZMA / LZ4 / LZ4HC、ブロック単位で並列
  src/lzma.rs                 UnityのLZMAブロック形式（5バイトのプロパティ + 生ストリーム）、`LzmaSettings`
  src/serialized.rs           SerializedFileのヘッダ、オブジェクトテーブル、externals、オブジェクトの読み取り
  src/stype.rs                SerializedType（型テーブルの1エントリ）
  src/typetree.rs             TypeTree / Node、blob + レガシーのパース
  src/typetree_read.rs        TypeTreeに駆動される汎用の値リーダ
  src/value.rs                `Val`、中立な値ツリーとそのアクセサ
  src/json.rs                 配列とblobを省略したVal -> serde_json
  src/reader.rs               バイトカーソル（エンディアン、アラインメント、上限付きのカウント）
  src/common_strings.rs       Unity組み込みの型ツリー文字列テーブル
  src/class_ids.rs            class id -> nameのテーブル
  src/sha256.rs               小さなSHA-256（追加の依存なしでノードのバイト列をハッシュ）
  src/writer.rs               バイトライタ（エンディアン、アラインメント、カウント）、`reader.rs`の逆
  src/typetree_write.rs       `TypeTree::write_root`: `Val` -> bytes、`typetree_read.rs`の逆
  src/serialized/             `parse.rs`（ヘッダ/メタデータ）、`write.rs`（`to_bytes`、`write_with`）、`object.rs`（`Object`、`ObjectMut`）
  src/bundle_write.rs         `Bundle::to_bytes` / `write`、`WriteOptions`（UnityFSの再パック）
  src/bundle_table.rs         ブロックテーブル + ディレクトリのエンコード、その圧縮ポリシー、`WriteReport`
  src/bundle_edit.rs          `Edit`、`Change`、`Bundle::edit` / `edit_path`
  tests/                      typetree_reader.rs（単体テスト）、samples.rs（実際のバンドル）、
                              serialized_write.rs、bundle_write.rs（実際のサンプルに対する書き込み経路）、
                              lzma_rewrite.rs（retargetのフィクスチャをLZMAブロック1個で書き換える）
crates/unity-model/           `Val`の上の型付きレイヤ（依存: unity-io, unity-textures, png, serde_json, anyhow）
  src/math.rs                 Vec3 / Quat / Mat4 (f32): TRS、mul、transform_point、inverse、カラムメジャーのJSON
  src/types.rs, fields.rs     PPtr、Aabb、Color、...; `Model`トレイト（`from_val` / `to_val`）とフィールド用のヘルパ
  src/object.rs               `Resolver`: PPtr（file id + path id）-> `Object`、`typed::<T>()`、`.resS`の参照
  src/classes/                クラスごとに1モジュール: game_object、transform、mesh（+ mesh_data、mesh_shapes）、
                              texture、material、shader、animation_clip（+ animation_curves）、avatar、
                              renderer（Mesh/SkinnedMeshRenderer、MeshFilter）、animator（+ AnimatorController）、
                              mono_behaviour
  src/scene/                  GameObject <-> Transformの階層: ルート、ローカル/ワールド行列、深さ、パス、コンポーネント
  src/export/                 メッシュ -> 中立JSON / OBJ+MTL、テクスチャ -> RGBA8 -> PNG、マテリアル -> JSON
  tests/                      scene.rs、assets.rs、roundtrip.rs（実際のサンプルバンドル）
crates/unity-asset/          Unityプロジェクトの**テキストアセット**を主要な入力とする（依存: unity-yaml, unity-yaml-bridge, unity-io, anyhow）
  src/asset.rs                `TextAsset::read` / `write` / `to_text`: 1ファイルの順序付きドキュメント、バイト単位で同一のラウンドトリップ
  src/split.rs                ヘッダ / `--- !u!<class> &<id>` マーカー / その間の改行（`split().join() == input`）
  src/document.rs             `TextDocument { class_id, file_id, type_name, val, source }`: フィールドツリーと、その元になったテキスト
  src/fidelity.rs             `Fidelity`（ラウンドトリップ、行単位の差分）と`Loss`（フィールドツリーが書き戻せないもの）
  src/scene.rs                テキストドキュメント -> `unity_model::scene::Scene`のオブジェクト（`m_TagString` -> `m_Tag`）
  src/diff.rs                 `unity diff`: `(path id, class)`で対応付けた両側のドキュメントを`Val`で比較する
  tests/round_trip.rs         `tests/data/{2019,2022}`の全フィクスチャがバイト単位で同一、さらにフィールド値と損失
crates/unity-textures/        テクスチャのデコード: BC、ASTC、PVRTC、Crunch、単純な形式（依存: anyhow, texture2ddecoder）
crates/unity-yaml/            UnityテキストYAMLのリーダ/ライタ（依存: anyhowのみ）
  src/document.rs             `parse`、`UnityDocument { class_id, file_id, type, stripped, body }`、`%YAML`/`%TAG`ヘッダ
  src/node.rs                 `Node::{Null, Bool, Int, Float, Str, Flow, FlowSeq, Seq, Map}`、`Text`（クォートの種類 + 生の表記）、`Number`（リテラル）、ビルダ、アクセサ
  src/parser.rs, syntax.rs    ブロックパーサ（マッピング、シーケンス、スカラー）とその行単位のヘルパ
  src/flow.rs                 `{...}` / `[...]`、複数行に折り返したフローコレクションを含む
  src/quoted.rs, scalar.rs    クォート/ブロックスカラーとエスケープ; スカラーの分類、Unityの浮動小数点の表記
  src/emit.rs                 ライタ: インデント、`key: `、`- `のエントリ、column 80を超えるフローの折り返し
  tests/                      fixtures.rs（ラウンドトリップ）、api.rs、robust.rs（不正な入力）、fixtures/（小さなアセット13個）
crates/unity-yaml-bridge/     `Val` <-> `Node`（依存: unity-io, unity-yaml）
  src/to_node.rs, from_node.rs   Val -> Node; Node -> Val（推論、またはテンプレートのValによる型付け）
  tests/bundle.rs             sample_bの全オブジェクトで Val -> Node -> テキスト -> Node -> Val が恒等
crates/unity-package/         `.unitypackage`コンテナ（依存: anyhow、pure-Rustバックエンドのflate2）
  src/tar.rs                  ustarのライタ/リーダ（tar crateもシェル呼び出しも使わない）; GNU `L`、pax `path`、`prefix`を読む
  src/package.rs              `Package`、`AssetEntry`: add_asset/add_folder/write/read/from_dir/unpack/problems
  src/meta.rs                 `Meta`のビルダ（`prefab`、`native`、`texture`、`mono`、`folder`、`for_extension`）とリーダ
  src/guid.rs                 `Guid`（小文字16進32桁）、SHA-256ダイジェストからv4の形で生成
  tests/fixtures.rs           実際に展開したパッケージのラウンドトリップ（存在しない場合はスキップ）
crates/unity-codec/           汎用のDXBCバイトコードのデコードとVal<->Meshバッファのヘルパ（依存: unity-io, anyhow）
  src/dxbc/                   DXBCコンテナ、display/opcode/operandのテーブル、プログラムのデコーダ
  src/mesh.rs                 `Val`から`Mesh`の頂点ストリームとインデックスバッファを取り出し、元に戻す（`patch_val`）
crates/unity-retarget/        Unity 2019.4 <-> 2022.3の変換（依存: unity-io, anyhow, serde_json）
  src/version.rs              `Version`（2019.4.31f1 / 2022.3.22f1）、コンテナとSerializedFileの数値
  src/rule.rs, src/lit.rs     `Rule`（path、op、既定のリテラル、`lossy`、`verified`）、`Op`、`Dir`; リテラル値
  src/rules/                  ルールテーブル、class idごとに1ファイル（mesh、material、texture2d、animation_clip、
                              transform、renderer、render_texture、sprite、shader、yaml_only、...）
  src/trees.rs, src/trees/    各エディタが書いた型ツリー（埋め込みblob）とそのハッシュ
  src/convert.rs              クラステーブルを1つの`Val`ツリーに適用する（どちらの方向にも）
  src/custom.rs               1フィールドの操作では済まない変換（マテリアルのキーワード、ストリーム化されたカーブの
                              要素数、RenderTextureの深度フォーマット、折り畳まれたマテリアルのint）
  src/rebuild.rs              変換できないクラス（Shader）のベストエフォートな再エンコード
  src/retarget.rs             ファイル全体: 値 -> 型ツリー -> SerializedFileのヘッダ -> コンテナ ->
                              `write_output`（ファイルを作る唯一の関数; 入力は読み取り専用）
  src/check.rs                `retarget check`
  src/report.rs, report/      ドロップレポート: 型、`to_json`、`markdown`
  tests/                      common/（フィクスチャの対応付け、リーフの差分）、explain.rs（差分のすべて）、round_trip.rs、
                              headers.rs、guards.rs（入力には決して書き込まない）
  examples/                   テーブルを書いたときに使ったツリー/フィールドのダンプ
crates/unity-cli/             バイナリ`unity`
  src/main.rs, cmd/*.rs       サブコマンドごとに1モジュール（`cmd/bundle_write.rs`: `bundle write`、`cmd/yaml_parse.rs`: `yaml parse`）
  src/input.rs                `Input::open`: バンドルかテキストアセットを、まず拡張子で、次に`%YAML`の探索で判定する
  tests/cli.rs, tests/diff.rs  バイナリのエンドツーエンドテスト
```

`unity-io`は純粋なパーサのままだ: `unity-codec`にもテクスチャのデコーダにも依存せず、idテーブルより先のクラスは何も知らない。型付きの意味はすべて`unity-model`にあり、`unity-model`はテクスチャのデコードのために`unity-textures`（`crates/unity-textures`）をリンクする。

## ライブラリ API

```rust
let bundle = unity_io::Bundle::open("avatar.vrca")?;       // UnityFSのみ
for file in bundle.files() {                                // &[SerializedFile]
    for obj in file.objects() {                             // &[ObjectEntry]
        let tree = file.type_tree(obj.class_id);            // Option<&TypeTree>
        let val  = file.read_object(obj)?;                  // Val（汎用のフィールドツリー）
    }
}
let blob = bundle.resource("CAB-xxxx.resS");                // Option<&[u8]>
```

ほかにも: `Bundle::from_bytes`、`header()`、`blocks()`、`nodes()`、`node_bytes()`、`resources()`、`SerializedFile::{class_counts, class_name, object_name, read_object_checked, layout_issues}`。不正な入力は`Err`を返し、決してパニックしない。`UnityWeb`/`UnityRaw`のバンドルは明確なメッセージとともに拒否する。

## 書き込みパス (`unity-io`)

```rust
let mut bundle = unity_io::Bundle::open("in.bundle")?;
let file = &bundle.files()[0];
let mut val = file.object(path_id).unwrap().read_val()?;          // Object::read_val
// ... `val` を変更する ...
bundle.edit(&[unity_io::Edit::value(0, path_id, val)])?;          // (ファイルインデックス、path id、新しい Val)
bundle.write("out.bundle", &unity_io::WriteOptions::like(&bundle))?;
```

- `SerializedFile::to_bytes()` と `write_with(&[ObjectEdit { path_id, value }])`: ヘッダ（version < 22 と 48 バイトの version >= 22 の両レイアウト）、メタデータ、オブジェクトテーブル、スクリプト、externals、ref 型、ユーザー情報、オブジェクトデータ。型ツリーは**元のバイト列**のまま書き戻され（再生成は決してしない）、メタデータとデータの間のギャップ、オブジェクト間のパディング、最後のオブジェクトの後ろの末尾は保持され、オブジェクトのオフセットは新しいレイアウトから再計算される（サイズが変わらない限り同一）。編集されたオブジェクトは 8 バイト境界から始まる（Unity と同じ挙動）。
- `TypeTree::write_root` はリーダの完全な逆写像: すべてのプリミティブ、アラインされた `string`、`vector`、バイトブロブ、`TypelessData`、PPtr、`OffsetPtr`、`kAlignBytes` パディング、構造体の配列。整数は範囲チェックされ、誤った `Val` の種別はエラーになる（パニックしない）。
- 外科的な編集には `Object::read_val`、`ObjectMut::{read_val, set_val, replace_bytes}`（`Bundle::file_mut(i)`、`SerializedFile::object_mut(path_id)`）を使う。`Change::Bytes` は生ボディ用の逃げ道である。
- `Bundle::to_bytes(&WriteOptions)`、`Bundle::write(path, &options)`、`Bundle::edit`、`Bundle::edit_path`（一時ファイル経由で書き込み、リネームする）、`Bundle::to_bytes_report`（同じバイト列に加えて、選択された内容を表す [`WriteReport`]。`WriteReport::to_json` で JSON 出力できる）。`WriteOptions { compression: None|Lz4|Lz4Hc|Lzma, block_size (デフォルト 128 KiB、0 = 1 ブロック), preserve_node_order, reuse_blocks, info_flag_bits, info_compression, lzma: LzmaSettings, inherit_lzma_dict, stream_hash }`。`WriteOptions::like(&bundle)` は圧縮、ブロックレイアウト、ブロックテーブルのストリームハッシュ、LZMA 辞書をソースからコピーする（したがって未変更のバンドルはバイト単位で同一に出力される）。
- LZMA ブロックは `lzma-rs` ではなく `lzma-rust2`（`src/lzma.rs`）による: プリセット 6（0..9、`LzmaSettings`）と、置き換えたブロックのプロパティバイトから継承した辞書を使うため、出力は Unity 自身のエンコーダに対して 1 % の何分の一かの差に収まる（下記のサイズを参照）。`the uploader` はプリセット 2 でパックしており、`LzmaSettings::new(2, dict)` がそれを再現する。
- `Bundle::rename_node(old, new)` / `rename_nodes(&[(old, new)])` はディレクトリパスを書き換える（アップローダの CAB 名パッチ）。ノードのペイロードとオフセットはそのままである。
- `reuse_blocks`（デフォルト）では、境界・圧縮種別・デコード後の内容が変わっていないブロックは格納されたままコピーされ、未変更のブロックテーブルも同様である。`reuse_blocks: false` はすべてを再圧縮する。

### 観測したコンテナレイアウト（Unity 2022.3.22f1、sample_a と sample_b）と書き込まれる内容

- ヘッダ: `UnityFS\0`、version 8、`5.x.x`、リビジョン、合計サイズ、圧縮/非圧縮のテーブルサイズ、フラグ `0x243` = テーブルを LZ4 として圧縮しつつ LZ4HC と*ラベル付け*（下位ビット `0x3`）+ `0x200`（データ開始を 16 にアライン）+ `0x40`。16 にパディングされるのでテーブルはバイト 64 から始まる。データブロックは 16 にパディングされたテーブルに続き、ブロック同士は**間にパディングなしで**隙間なく格納される。ディレクトリノードは伸長後のストリームを隙間なくタイル状に覆う。これらのファイルではテーブルの 16 バイトのストリームハッシュはすべてゼロであり、`WriteOptions::stream_hash`（および `WriteOptions::like`）はソースの値を書き戻す。
- Unity は各サンプルを、ストリーム全体を保持する**1 個の LZMA ブロック**（ブロックフラグ `0x41`）として書いていた（sample_b 65,269,451 B -> 12,653,270 B、sample_a 314,620,204 B -> 98,406,199 B）。
- SerializedFile（version 22）の内部では、オブジェクトは 8 の倍数から始まり（offset % 16 は 0 か 8）、オブジェクトの後のギャップは 0、1、4、5 バイトのゼロパディングである。各オブジェクトの `byte_size` は型ツリー上のサイズと厳密に一致する。
- 書き出されたバンドル: `block_size` バイトの LZ4（デフォルト）または LZMA ブロック。LZ4 で縮まないブロックは type none で格納される。フラグは `0x40` ビットと `0x200` のパディング規則を保つ。
- **ブロックテーブルは常に圧縮して書き出される。** 計測したすべてのバンドルは、ブロックが何を使っていても下位ビット `0x3` を保っており、`the bundle notes we measured` には実験「`block_info` 非圧縮（type 0）-> VRChat のスキャンに失敗」が「LZ4 -> 通過」の隣に記録されている。そのためライタはソースのテーブル種別（または `info_compression`、または LZ4HC ラベルの LZ4）を維持し、テーブルが変わっていなければ圧縮済みバイト列をコピーする。フラグビット 0 にフォールバックすることは決してなく、圧縮すると*大きくなる*テーブルは格納するのではなくエラーとする。テーブルに対する `Compression::None` は明示的に要求した場合（`info_compression: Some(None)`）にのみ到達できる。

### 実サンプルでの結果（`cargo test --release`、`unity bundle roundtrip`）

| チェック | sample_b（3330 オブジェクト） | sample_a（4919 オブジェクト） |
|---|---|---|
| 全オブジェクト: `Val -> bytes -> Val` が厳密に一致（f32 ビット、NaN） | はい | はい |
| 全オブジェクト: エンコード後のバイト列 == 元のバイト列（したがって長さ == `byte_size`） | はい、0 件相違 | はい、0 件相違 |
| `SerializedFile::to_bytes` == 元のノードのバイト列 | バイト単位で一致 | バイト単位で一致 |
| LZ4 / None / LZMA で再パック: ノードリスト（名前、フラグ、サイズ）と伸長後のペイロード | 一致 | 一致（LZ4） |
| 再パックを再読込: すべての `Val` が一致 | 3330 / 3330 | 4919 / 4919 |
| 再パックをさらに再パックすると同じバイト列になる（冪等性） | はい（LZ4、None、LZMA） | はい（CLI、LZ4） |
| 再パック後の `.resS` の sha256 == 元 | はい（`735a6118...3d4a`） | はい（`ac3c86a4...d371`） |
| `WriteOptions::like` でファイル全体がバイト単位で一致 | **はい**（12,653,446 B） | **はい**（98,406,375 B） |

ファイル全体の同一性が得られるのは、未変更のブロックと未変更のブロックテーブルが格納されたままコピーされるからである。**再圧縮した出力は設計上 Unity のバイト列とは異なる**: LZ4 出力（sample_b で 22.0 MB、sample_a で 148.8 MB）は別のコーデックであり、LZMA 出力は別のエンコーダのバイト列である。再圧縮した再パックで最初に異なるバイトはオフセット 34（0 始まり。LZ4 でも LZMA でもヘッダの合計サイズフィールド）にあり、続いてテーブルサイズとフラグ（LZ4 では `0x243` -> `0x242`: テーブルが LZ4HC ではなく LZ4 とラベル付けされる）と、圧縮バイト列が異なるためテーブル以降のすべてが異なる。伸長後の内容、ノードテーブル、すべてのオブジェクトは同一である。編集の後は（ストリーム全体を保持している）その 1 個のブロックが変わるので再圧縮され、テーブルとヘッダのサイズが再構築される。編集されたオブジェクトはサイズが変わりうる: 後続のオブジェクトは移動し、テーブル上のオフセットが書き換えられる。リソースには一切触れない。

**保持されないもの**: 再圧縮時の圧縮バイト列（上記参照）。ブロックテーブルのストリームハッシュは、`stream_hash`（または `WriteOptions::like`）がソースの値を引き継がない限りゼロとして書き出される。`UnityWeb`/`UnityRaw` または version < 17 のファイルは拒否され、書き出されることはない。

### LZMA サイズ: 旧エンコーダと新エンコーダ（1 個の LZMA ブロック、`block_size: 0`、`reuse_blocks: false`）

`lzma-rs` 0.3.0（以前のライタ）はハードコードされた 8 MiB 辞書とプロパティバイト `0x16` でほぼリテラルのみのストリームを出力していた。現在ライタが使っているのは、プリセット 6 とソースの辞書（`inherit_lzma_dict`）を用いる `lzma-rust2` 0.13 である。数値はブロックのバイト数であり、新しい数値はファイル全体である。

| バンドル | ソース | Unity のブロック | `lzma-rs`（旧） | `lzma-rust2` preset 6（新） |
|---|---|---|---|---|
| `/tmp/sm4task/sample_a.bundle` (98,406,375 B) | 98,406,375 | 98,406,199 | 163,792,946 (1.66x) | 98,484,161 (1.0003x) |
| `/tmp/sm4task/sample_b.bundle` (12,653,446 B) | 12,653,446 | 12,653,270 | 26,033,415 (2.06x) | 12,674,755 (1.0017x) |
| `crates/unity-retarget/tests/data/lzma/2022.bundle` | 46,328 | 46,168 | 135,723 (2.93x) | 47,381 (1.02x) |
| `crates/unity-retarget/tests/data/lzma/2019.bundle` | 47,375 | 47,222 | 132,842 (2.80x) | 47,269 (1.00x) |
| `crates/unity-retarget/tests/data/lz4/2022.bundle` | 123,253 | 123,077 (LZ4) | 135,723 (1.10x) | 47,004 (0.38x) |
| `crates/unity-retarget/tests/data/lz4/2019.bundle` | 114,629 | 114,462 (LZ4) | 132,842 (1.16x) | 47,269 (0.41x) |
| `crates/unity-retarget/tests/data/uncompressed/2022.bundle` | 372,032 | 371,872 (格納) | 135,723 (0.36x) | 47,004 (0.13x) |
| `crates/unity-retarget/tests/data/uncompressed/2019.bundle` | 369,127 | 368,976 (格納) | 132,842 (0.36x) | 47,269 (0.13x) |

プリセット 2（`the uploader` が採用しているもの）は `lzma/2022.bundle` に対して 47,381 B を 75 ms かける代わりに 53,275 B（Unity の 1.15x）を 6 ms で得る。プリセット 9 は 6 と同じ計測値になる。ブロックテーブルはどの場合も小さくなる（Unity 自身のテーブルはアバター用バンドルで 173 -> 103 B、153 -> 89 B、153 -> 87 B、153 -> 86 B、219 -> 110..112 B。このライタは `lz4_flex` で 153 -> 93 B に達する）。
## CLI: `unity`

**入力はパスが指し示すものそのものである。** すべてのコマンドは1つのパス（`info` では複数）を取り、拡張子から判断する:

| 拡張子 | 入力 |
|---|---|
| `.unity .prefab .asset .mat .anim .controller .mask .overrideController .physicMaterial .renderTexture .meta` | テキストアセット（`unity-asset`） |
| `.unity3d .bundle .vrca .bytes .ab` | バンドル（`unity-io`） |
| それ以外 | ファイルが `%YAML` で始まればテキストアセット、そうでなければバンドル |

テキストアセットは Unity の元々の入力形式であり、現在は主要な形式でもある。同じ `unity ls / peek / objects / tree / yaml / yaml parse / materials / anims / info / scene` コマンドが、`.unity`、`.prefab`、`.asset`、`.mat`、`.anim`、`.controller`、`.mask`、`.meta` またはバンドルのノードに対して、同じフラグと同じ JSON 形状で答える（バンドルが `PPtr` を通じて解決する名前だけはテキストでは `null` のままである。テキストアセットは同じファイル内のオブジェクトではなく、他の*ファイル*を参照するからだ）。`.prefab` を名指しすることは、`unity scene` がバンドルの prefab 階層に対して行うことと同じなので、prefab に別のコマンドは要らない。`bundle write`、`bundle roundtrip`、`extract`、`retarget`、`retarget check`、`package*`、`avatar`、`meshes`、`textures`、`formats` はバンドルを必要とし、テキストアセットはそう述べるエラーで拒否する。

すべてのコマンドは `--json` を受け取り、そうでなければコンパクトな人間向け形式を出力する。どのストリームが何を運ぶか、および終了コードについては下の **出力契約** を参照。`--strict` は末尾のバイト列（型ツリーがオブジェクトのサイズより少なくしか消費しなかった場合）とレイアウトの問題もエラーにする。

### サブコマンドにハイフンは使わない

コマンドは名詞と、動詞を持つ場合はスペースで区切ったその動詞である: `unity bundle write`、`unity bundle roundtrip`、`unity retarget check`、`unity yaml parse`。1語のコマンド（`info`、`ls`、`tree`、`peek`、`formats`、`objects`、`extract`、`retarget`、`scene`、`textures`、`meshes`、`materials`、`anims`、`yaml`、`get`、`paths`、`set`、`diff`、`usage`）は綴りを変えない。ハイフン付きの綴りも隠しエイリアスも存在しない: `unity bundle-write` は未知のサブコマンドである。エラーエンベロープはスペース区切りの名前（`"command":"bundle write"`）を運ぶ。名詞グループは素の `clap` サブコマンド enum なので、新しいグループ（`unity package list`、`unity package unpack`、…）も同じように追加される。

`unity retarget`（変換）と `unity yaml`（ドキュメントダンプ）は動詞とグループを共有する: 最初の引数が `check` でも `parse` でもなければ、それが位置引数の入力である。

## 出力契約

すべてのサブコマンドは1つの規則に従い、スクリプトと AI エージェントはそれを前提にしてよい:

**標準出力はデータのみである。** 運ぶのは次のいずれかである:

1. `--json` が与えられたときは、ちょうど1つの JSON ドキュメント
2. `--json` なしで `--out -` が与えられたときは、生成された**ファイルのバイト列**

それ以外は決して標準出力に届かない。

**人間が読めるものはすべて標準エラー出力へ**、両モードとも: 人間向けの結果テキスト、表、要約、進捗、警告、ログ出力。したがって `--json` なしでは、報告系コマンド（`info`、`ls`、`paths`、`tree`、…）はテキストを標準エラー出力に書き、標準出力は空のままにする。

```sh
unity info a.bundle --json   > doc.json     # JSON ドキュメント1つ、キーはソート済み
unity info a.bundle         2> report.txt   # 標準出力は空、レポートは標準エラー出力
unity set a.prefab --field m_Name --value Bot --out - > a.prefab   # バイト列が標準出力へ
```

* `--json` は**グローバルフラグ**である: `unity --json <sub> …` と `unity <sub> … --json` のどちらも動く。
* `--json` の出力はキーがソートされた1つのドキュメントで、数値は数値として、パスはそのまま、どちらのストリームにも色や進捗の装飾はなく、実行間でバイト単位で同一である。
* `formats` は `--json` なしでも JSON を出力する。これはヒストグラムであり、その JSON が*そのまま*データである。

### エラー

`--json` では標準出力にちょうど `{"error":"please read stderr"}`（1行）が入り、標準エラー出力にはちょうど1つのオブジェクトが入る:

```json
{"error":{"message":"no field m_Nam in the document body; nearest existing sibling: m_Name",
          "kind":"usage","command":"get",
          "hint":"no field m_Nam in the document body; nearest existing sibling: m_Name"}}
```

`kind` は `usage`、`input`、`io`、`internal` のいずれかである。`command` はサブコマンド名を示す。`hint` は提案がないときは省略される。`--json` なしでは標準出力は空のままで、標準エラー出力に従来どおり `error: …` が入る。

### 入力

入力パスを取るすべてのコマンドは、標準入力のための `-` と、任意のパスを受け付ける: 名前付きパイプ（`mkfifo p`）、`/dev/fd/N`、`/dev/stdin`、プロセス置換。パスは開かれて EOF までメモリに読み込まれる。サイズのための stat も seek も mmap も行われないので、パイプはファイルと同じように動く。2つの入力を持つコマンド（`diff`）では `-` は最大1回しか使えない。

内容の種類があいまいなとき（拡張子なし、標準入力）は先頭のバイト列が決める: `UnityFS\0` はバンドル、`%YAML` または `--- !u!` はテキストである。`--as-kind bundle|text` はそれを強制する。どちらでもない内容に対するエラーは、そのフラグを打開策として名指しする。

### 出力

`--out` は通常ファイル、名前付きパイプ、`/dev/fd/N`、または `-`（標準出力。`--json` なしのときのみ。`--json` とともに使うとコマンドは `hint:"pass --out <file> or drop --json"` で拒否する）でありうる。通常ファイルでないターゲットは1パスで書き込まれる: seek も、一時ファイルとリネームも、パスを読み戻すこともなく、`--force` も要らない。

バイト列を書く処理はすべて1つの共有ライタを通る（`crates/unity-cli/src/write/`: 出力先とレポートが `mod.rs`、範囲が `partial.rs`、`pwrite` が `file.rs`、ファイル全体の置換が `atomic.rs`）。例外は `retarget` だけである: `crates/unity-retarget` がその書き込み（`retarget::write_output`）を所有し、入力を読み取り専用のまま保ち、`--output -` を拒否する。通常ファイルでない `--output` は通常ファイルで上書きリネームされるので、`unity retarget` はパイプへストリームできない。

* **ファイル全体の書き込み**はアトミックである: 同じディレクトリの一時ファイル、`sync_all`、ターゲットへの `rename`、元のパーミッションは保持される。
* コマンドが変更したバイト範囲を知っている場合、**各範囲は長さを保ち**、ターゲットは**そのバイト列の出どころのファイルそのもの**であり（`set --in-place` は1つの範囲を差し替える）、その範囲だけが書き込まれる — unix では `FileExt::write_at`（`pwrite`）、Windows では `FileExt::seek_write` — そしてファイルは1回 `sync_all` される: inode は変わらず、他のバイトは触られず、ファイルは全体として読み書きもされない。
* 長さが変わる編集、範囲情報を持たないコマンド、または*他の*ターゲット（新しい `--out` パス、`--force` が置き換えるファイル）はファイル全体を書き込む。
* ターゲットがすでに新しいバイト列を持っているときは何も書き込まれない。

部分書き込みは**アトミックではない**: 途中でクラッシュするとファイルは半分だけ編集された状態で残り、いくつかの範囲には新しいバイト列、他の場所には古いバイト列が入る。だからこそ、これは `--out` がバイト列を読み出したファイルそのものであるとき（呼び出し側は `--in-place` で既にそのリスクを負っている）に限って行われ、別のパスに作成中のファイルに対しては決して行われない。

クローン/reflink コピー（`clonefile`、`FSCTL_DUPLICATE_EXTENTS_TO_FILE`）は使わない: 長さの変わる編集では変更後のすべてのバイトが移動するので、クローンは I/O を1つも節約せず、両プラットフォームのクローン API は所有権・アラインメント・失敗の仕方で異なるからである。NTFS（変更範囲のまとめた書き込みが最も重要になる場所）には `seek_write` の範囲書き込みを使い、APFS はその場で編集する場合に同じ `pwrite` の経路を使う。

書き込みを報告するコマンドはそれを JSON ドキュメントに次のように入れる:

```json
"write":{"bytesWritten":11,"partial":true,"ranges":[[3306,11]]}
```

`bytesWritten` は実際に書き込まれたバイト数である: 部分書き込みの経路では変更範囲の合計、ファイル全体の経路ではファイルサイズ、何も必要なかったときは `"unchanged":true` とともに 0。`partial` はどちらの経路を通ったかを示し、`ranges` は書き込んだ `[offset,length]` の組を並べる。同じ数値は標準エラー出力にも `wrote 11 bytes (1 ranges, partial)` として出る。

### 終了コード

| コード | 意味 |
|---|---|
| 0 | 成功 |
| 1 | 報告することがない、または差分なし（`diff`、`bundle roundtrip`、存在しないパスへの `get`） |
| 2 | 使用方法: コマンドラインが意味をなさない |
| 3 | 入力: アセットが読めない、またはコマンドが必要とするものではない |
| 4 | I/O: 結果の書き込みに失敗した |
| 5 | 内部: プログラムが自己矛盾した |

### AI エージェント向け

標準出力はデータのみ（`--json` なら JSON、`--out -` ならファイルのバイト列）である。人間が読むものはすべて**標準エラー出力**から読むこと。失敗時は標準出力が `{"error":"please read stderr"}` で、標準エラー出力に `kind`、`command`、および存在すれば `hint` を持つエラーオブジェクトが入る。

| コマンド | 動作 |
|---|---|
| `unity info [--json] [--strict] <input...>` | ノード/ドキュメント、バンドルの SerializedFile 数、Unity バージョン（テキストアセットはディスク上にそれを持たない）、クラス一覧（クラス id、名前、件数）。`--strict` はすべてのオブジェクトをパースする |
| `unity ls <input> [--class ID\|Name] [--limit N] [--json]` | パス id、クラス、サイズ、安価に到達できる場合の名前（`m_Name` までしか読まない） |
| `unity tree <input> --class ID\|Name [--index N] [--json]` | クラスの型ツリー（バンドル: 型ツリーから。テキスト: パースしたフィールドの和集合）。`--index` は MonoBehaviour スクリプトのバリアントを選ぶ |
| `unity peek <input> --class ID\|Name [--path-id ID] [--depth N] [--strict] [--json]` | 1つのオブジェクトのフィールドツリー。`--depth` より下のネストした値は要約される |
| `unity diff <a> <b> [--json] [--only-added\|--only-removed\|--only-changed] [--max-items N] [--path-id N] [--class C]` | 2つのテキストアセットまたは2つのバンドルの間で何が異なるか、ドキュメント単位・フィールド単位で。等しければ 0、異なれば 1、エラーなら 2 で終了する |
| `unity formats <bundle>` | `m_Width`/`m_Height`/`m_TextureFormat`/`m_MipCount` に対する Texture2D ヒストグラム（常に JSON） |
| `unity objects <bundle> --out DIR [--class C] [--max-bytes N] [--max-array N] [--strict] [--json]` | クラスごとの `DIR/<id>_<Class>/objects.json`、形状は `{"class","classId","count","objects":[...]}`。巨大な配列やバイト塊は `{"elided":true,"len":N,...}` になる。識別用フィールド（名前、id、サイズ、フォーマット、PPtr）は決して省略されない |
| `unity bundle write <in> <out> [--compression none\|lz4\|lzma] [--json]` | 再パック: すべての SerializedFile を再シリアライズし、リソースをバイト単位でコピーし、すべてのブロックを再圧縮する（既定は lz4）。ノード表（オフセット、フラグ、サイズ、sha256）、ブロック要約、サイズ、入出力ファイルの sha256 を出力する |
| `unity bundle roundtrip <in> [--compression ...] [--json]` | 読み取り -> 書き込み -> 読み取り。ノード単位の等価性（名前、フラグ、サイズ、バイト列）、オブジェクト単位の `Val` の等価性、冪等性（2回目の再パックがバイト単位で同一）、元の設定での再パックが入力ファイルを再現するかどうかを報告する。差分があれば 1 で終了する |
| `unity extract <bundle> --out DIR [--strict] [--json]` | すべての SerializedFile ノードとルーズなリソースノード（`.resS`、`.resource`、…）に加え、サイズと SHA-256 を持つ `manifest.json` を書き出す |
| `unity retarget <in.bundle> <out.bundle> --to 2019.4\|2022.3 [--force] [--json] [--report PATH.md]` | バンドルを別の Unity バージョンへ変換し（値、型ツリー、SerializedFile ヘッダ、UnityFS コンテナ）、常にドロップレポートを出力する。入力ファイルは決して変更されない |
| `unity retarget check <bundle> --at 2019.4\|2022.3 [--json]` | 変換せずに、対象バージョンと一致しないすべてのオブジェクト、`serializedVersion`、コンテナヘッダを報告する（読み取り専用） |
## バージョン retarget (`unity retarget`)

`crates/unity-retarget` は 1 つのルール表から、バンドルを Unity **2019.4.31f1** と **2022.3.22f1** の間で双方向に変換する。すべてのルールは、同じ 15 個のフィクスチャを両方のエディタで保存し(`/Volumes/D/work/unity-version-diff`、読み取り専用)、得られた `Val` ツリーと型ツリーを diff して計測したものである。表の中で `unverified` と書かれていない項目に推測は無い。

```sh
unity retarget in.bundle out.bundle --to 2022.3
unity retarget in.bundle out.bundle --to 2019.4 --report drop.md --json
unity retarget check bundle.bundle --at 2019.4 --json
```

* **入力は読み取り専用である。** 結果は常に*新しい*パスへ書き出される。出力が入力と同一なら `--force` があっても拒否する。既存の出力は `--force` があるときのみ置き換える。`retarget check` は何も書かない。この crate が作るファイルはすべて `retarget::write_output` を通る。`tests/guards.rs` は、1 回の実行で入力の sha256 と mtime が変わらないこと、および他のどのモジュールも書き込み用にファイルを開かないことを検証する。
* **損失は警告して継続する**(終了コード 0)。レポートは破棄されたものと、値は保持したが意味が変わったものを列挙する。JSON 版は同じフィールドを `"kind"`、`"lossy"`、`"verified"`、`"hits"`、`"lostHits"` として持つ。
* **コンテナも retarget される**: UnityFS フォーマット 7 <-> 8、flags `0x43` <-> `0x243`、SerializedFile バージョン 21 <-> 22、`unityVersion` `2019.4.31f1` <-> `2022.3.22f1`。オブジェクトは書き換えたのにヘッダがまだ 22 のままのバンドルは 2019 のバンドルではないので、変換した各ファイルは書き出す前に `retarget check` で対象バージョンに対して再検査する。

ルール表(`crates/unity-retarget/src/rules/`、クラス id ごとに 1 ファイル)。行は `2019 -> 2022` の向きで書かれており、逆方向はその逆写像である(`add` <-> `drop`、`rename` は両方向):

| クラス | フィールド | 操作 (2019 -> 2022) | デフォルト / マッピング | lossy | verified |
|---|---|---|---|---|---|
| Transform (4) | `(node)` | 1 <-> 2 | - | いいえ | はい |
| Material (21) | `(node)` | 6 <-> 8 | - | いいえ | はい |
| Material (21) | `m_ShaderKeywords` | 空白で結合した 1 個の文字列 <-> m_ValidKeywords; m_InvalidKeywords には 2019 側のスロットが無い | - | はい | はい |
| Material (21) | `m_InvalidKeywords` | insert | [] | はい | はい |
| Material (21) | `m_SavedProperties/m_Ints` | ダウングレード時、整数プロパティは float プロパティになる | - | はい | いいえ |
| Material (21) | `m_BuildTextureStacks` | insert | [] | はい | はい |
| MeshRenderer (23) | `m_StaticShadowCaster` | insert | 0 | はい | はい |
| MeshRenderer (23) | `m_RayTraceProcedural` | insert | 0 | はい | はい |
| MeshRenderer (23) | `m_EnlightenVertexStream` | insert | <struct of 2> | はい | はい |
| MeshRenderer (23) | `m_RayTracingMode` | 値は保持(意味が変わる) | 0 / 3 | いいえ | いいえ |
| Texture2D (28) | `m_IsAlphaChannelOptional` | insert | false | はい | いいえ |
| Texture2D (28) | `m_MipsStripped` | insert | 0 | はい | はい |
| Texture2D (28) | `m_MipmapLimitGroupName` | insert | "" | はい | はい |
| Texture2D (28) | `m_PlatformBlob` | insert | <0 bytes> | はい | はい |
| Texture2D (28) | `m_IgnoreMasterTextureLimit` | `m_IgnoreMasterTextureLimit` <-> `m_IgnoreMipmapLimit` | - | いいえ | いいえ |
| Texture2D (28) | `m_CompleteImageSize` | int <-> unsigned int | - | はい | はい |
| Texture2D (28) | `m_StreamData` | 1 <-> 2 | - | いいえ | はい |
| Texture2D (28) | `m_StreamData/offset` | unsigned int <-> UInt64 | - | はい | はい |
| Texture2D (28) | `m_ColorSpace` | 値は保持(意味が変わる) | 0 / 1 | いいえ | いいえ |
| Mesh (43) | `(node)` | 10 <-> 11 | - | いいえ | はい |
| Mesh (43) | `m_CookingOptions` | insert | 30 | はい | はい |
| Mesh (43) | `m_StreamData` | 1 <-> 2 | - | いいえ | はい |
| Mesh (43) | `m_StreamData/offset` | unsigned int <-> UInt64 | - | はい | はい |
| AnimationClip (74) | `(node)` | 6 <-> 7 | - | いいえ | はい |
| AnimationClip (74) | `m_FloatCurves/*` | 1 <-> 2 | - | いいえ | はい |
| AnimationClip (74) | `m_FloatCurves/*/flags` | insert | 0 | はい | はい |
| AnimationClip (74) | `m_PPtrCurves/*` | 1 <-> 2 | - | いいえ | はい |
| AnimationClip (74) | `m_PPtrCurves/*/flags` | insert | 0 | はい | はい |
| AnimationClip (74) | `m_ClipBindingConstant/genericBindings/*/isIntCurve` | insert | 0 | はい | はい |
| AnimationClip (74) | `m_ClipBindingConstant/genericBindings/*/isSerializeReferenceCurve` | insert | 0 | はい | はい |
| AnimationClip (74) | `m_MuscleClip/m_Clip/data/m_StreamedClip` | 1 <-> 2 | - | いいえ | はい |
| AnimationClip (74) | `m_MuscleClip/m_Clip/data/m_StreamedClip` | curveCount は unsigned int -> UInt16 + 新規 discreteCurveCount: 型ツリーのみからの判断で、ラウンドトリップでは未検証 | - | はい | いいえ |
| RenderTexture (84) | `(node)` | 3 <-> 5 | - | いいえ | はい |
| RenderTexture (84) | `m_IsAlphaChannelOptional` | insert | false | はい | いいえ |
| RenderTexture (84) | `m_EnableRandomWrite` | insert | false | はい | はい |
| RenderTexture (84) | `m_ShadowSamplingMode` | insert | 2 | はい | はい |
| RenderTexture (84) | `m_DepthFormat` | enum 1 <-> GraphicsFormat 90 は実測、他の値は推定 | - | はい | いいえ |
| RenderTexture (84) | `m_TextureSettings/m_Aniso` | 値は保持(意味が変わる) | 0 / 1 | いいえ | いいえ |
| SkinnedMeshRenderer (137) | `m_StaticShadowCaster` | insert | 0 | はい | はい |
| SkinnedMeshRenderer (137) | `m_RayTraceProcedural` | insert | 0 | はい | はい |
| SkinnedMeshRenderer (137) | `m_RayTracingMode` | 値は保持(意味が変わる) | 0 / 3 | いいえ | いいえ |
| Sprite (213) | `m_Bones/*/guid` | insert | "" | はい | いいえ |
| Sprite (213) | `m_Bones/*/color` | insert | <struct of 1> | はい | いいえ |

変換不要(実測、ルール無し): `AssetBundle` (142) は各ビルドが割り当てるパス id だけが異なる。`AvatarMask` (319) はバイト単位で同一。`GameObject` (1)、`Animator` (95)、`AnimatorController` (91) は変化するフィールドを持たない。

変換不可: `Shader` (48) — 型ツリーが再構成され(1481 <-> 2324 ノード)、コンパイル済みプログラムはバージョン固有である。オブジェクトは対象の型ツリーに対して再エンコードされる。バンドルはロードでき、シェーダのペイロードは無意味なままで、実行時に警告を出す。lossy 扱いの任意項目ではない。ファイル内の何物でも復元できず、シェーダは対象エディタでコンパイルする必要がある。

YAML のみの差分(バンドルの型ツリーには存在しないためルール無し。`rules/yaml_only.rs` に列挙): `Transform.m_RootOrder`(削除)/ `m_ConstrainProportionsScale`(追加)で、YAML 側の `serializedVersion` は 2、`Material.m_Parent` / `m_LockedProperties`、`AnimationClip.m_EditorCurves[].flags`、`MeshRenderer.m_AdditionalVertexStreams`、そして `TextureImporter` の `.meta` バージョン 11 -> 12 と 11 個の新規インポータフィールド — この crate は `.meta` ファイルを書かないため、最後のものはここでは**未実装**である。

ラウンドトリップ(`tests/round_trip.rs`): `2022.3 -> 2019.4 -> 2022.3` は変換した各型のすべての値を返すが、例外はテクスチャあたり 1 個の葉 `Texture2D.m_IsAlphaChannelOptional` である。2022.3 は 3 個の圧縮(DXT1)テクスチャで `true` を書いており、2019.4 のデフォルトは `false` で、そのデフォルトは `unverified` のうちの 1 つである。ラウンドトリップが生む他のすべての差分は `lossy` ルールのパス上にある。変換した 15 クラスのうち 8 クラスが `lossy` ルールを持ち、残りは 1 つも持たない。

**受け入れ(Windows のエディタ、2019.4.31f1 はウィンドウ表示、2022.3.22f1 は `-batchmode`)。** retarget したバンドルは、エディタ自身が出力したバンドルと同じアセット、同じフィールド値でロードされる:

| バンドル | エディタ | アセット | 失敗 | メッシュ | マテリアル | テクスチャ | クリップ | prefab |
|---|---|---|---|---|---|---|---|---|
| エディタ自身の出力(対照) | 2022.3.22f1 | 16 | 0 | 1024 v、5766 tri | Standard / キーワード 0 | 64x64 mips 7、DXT1 | 1.0 s、カーブ 0 | 子 4、トランスフォーム 6 |
| 2019 -> 2022 (retarget 後) | 2022.3.22f1 | 16 | 0 | 1024 v、5766 tri | Standard / キーワード 0 | 64x64 mips 7、DXT1 | 1.0 s、カーブ 0 | 子 4、トランスフォーム 6 |
| エディタ自身の出力(対照) | 2019.4.31f1 | 16 | 0 | 1024 v、5766 tri | Standard / キーワード 0 | 64x64 mips 7、DXT1 | 1.0 s、カーブ 0 | 子 4、トランスフォーム 6 |
| 2022 -> 2019 (retarget 後) | 2019.4.31f1 | 16 | 0 | 1024 v、5766 tri | Standard / キーワード 0 | 64x64 mips 7、DXT1 | 1.0 s、カーブ 0 | 子 4、トランスフォーム 6 |

オフラインゲート: 各バージョン 3 個のフィクスチャについて、ルール表は双方向で(非圧縮、lz4)**72 中 72**、(lzma)**71 中 71** の異なる葉を説明している。説明できない差分は残らず、変換後のツリーは対象エディタのツリーと葉単位で一致する。
## Unity YAML (`unity-yaml`, `unity-yaml-bridge`)

```rust
let docs = unity_yaml::parse(&text)?;                   // 順序付きの Vec<UnityDocument>
let name = docs[0].body.get("m_Name").and_then(|n| n.as_str());
docs[0].body.map_insert("m_Name", unity_yaml::Node::str("Cube"))?;
let text = unity_yaml::to_string(&docs);                // ヘッダ + `--- !u!<class> &<fileId>` のフレーミング

let doc = unity_yaml_bridge::object_document(class_id, path_id, &val);   // バンドルのオブジェクト -> ドキュメント
let yaml = unity_yaml_bridge::write_asset(&doc);
let back = unity_yaml_bridge::read_asset_like(&yaml, &val)?;             // 元の Val による型付け
```

手を加えていないファイルに対する `parse` と `to_string` は**バイト単位で同一**になる。スカラーは綴りを保つ（`Number` はリテラルを、`Text` はクォートのスタイルと折り返し行を保つ）。実際のエクスポートにあるUnityのテキストアセット16個（164ドキュメント、11,050行のprefabを含む）がすべてラウンドトリップし、prefabは約5 msでパースが終わる。フローコレクションは行幅が80カラムを超えるとカンマの後で折り返される（libyamlの規則で、継続行のインデントは+2）。Unityが長い `{fileID, guid, type}` 参照に対して行うのはこれと同じ挙動だ。空値は `key: ` になり、書き出す改行はLFのみ（入力のCRLFは受け付ける）。コメントは受け付けて捨てる。非対応で、行・カラム付きのエラーになるものは、アンカー/エイリアス、ドキュメントの `!u!` 以外のタグ、複合キー、タブインデントである。壊れた入力は `Err` を返す（切り詰めテストと改変テスト、ネストには上限がある）。`panic` はしない。

ブリッジの綴り（詳細は `unity_yaml_bridge` のドキュメントにある）: `Bool` -> `0`/`1`、浮動小数は最短のラウンドトリップ形式（Unityと同じく `Infinity`/`NaN`）、空文字列 -> `key: `、`Bytes` -> 小文字の16進、`Arr` -> ブロックシーケンス、`x/y/z/w` および `r/g/b/a` の構造体 -> 1行のフロー、`PPtr` -> `{fileID: <path id>}`（0でないファイルインデックスは `m_FileID: n` を付ける。バンドルはGUIDを持たないため）。何も追加せず名前も変えないので、YAMLを通して `read_asset_like` で読み戻した `Val` は*同一*になる（バリアントと浮動小数のビットも含む）。テキストだけでは `bool` か `int` か、`f32` か `f64` かは言えないので、元の `Val` が型テンプレートとして働く（テンプレートなしの `read_asset` は、int、テキストが `f32` の最短綴りなら `f32`、`{fileID: n}` なら `PPtr` と推論する）。

| コマンド | 内容 |
|---|---|
| `unity yaml <bundle> --out DIR [--check] [--json]` | 全オブジェクトを `DIR/<ClassId>_<pathId>.asset`（1つのUnity YAMLドキュメント）として書き出し、さらに `manifest.json`（class、classId、fileId、size）も出力する。`--check` は各ファイルを再パースし、`byteIdentical`（再出力がファイルと等しい）と `valIdentical`（読み戻しがオブジェクトと等しい）を報告する。失敗が1件でもあれば終了コードは非0になる |
| `unity yaml parse <file> [--json]` | YAMLアセットのドキュメント（class id、file id、type、フィールド数）と、再出力の `byteIdentical` 状態。`--json` は全ボディを含める（オブジェクトのキーはソート済み） |

フィクスチャの出自: `crates/unity-yaml/tests/fixtures/` には、「harusame Shabon Angel Set」の実際のUnityエクスポートからコピーした小さなアセット13個が入っている。その `.unitypackage` は `/Volumes/D/work/unity-yaml-fixtures/<guid>/asset` に展開済みである（読み取り専用。16ファイル全体のテストでは `UNITY_YAML_FIXTURES` がパスを上書きする）。コピー名 = guid: `New_Material.mat` 1d42c9a0…, `VRCExpressionParameters.asset` 7f3d8db2…, `VRCExpressionsMenu.asset` 46d49814…, `VRCExpressionsMenu_1.asset` 35ab9ba9…, `buibble_1.mat` 3166c3e1…, `habataki.anim` dd20a751…, `shabon_wing.controller` 74070e08…, `shape1..4.anim` 1045df9e… / 54ad08e5… / fbf87def… / 72ff9b9f…, `wing_growL.anim` a6269f3b…, `wing_growR.anim` 1ffeb803…。3つのprefab（各約240-270 KB）はコピーしていない。

## テキストアセット (`unity-asset`)

**テキストアセット**とは、バンドルが持つオブジェクトをUnityがYAMLにシリアライズしたものである — `.unity`、`.prefab`、`.asset`、`.mat`、`.anim`、`.controller`、`.mask`、`.overrideController`、`.physicMaterial`、`.renderTexture`、そしてインポータの `.meta` ファイル（そのまま保持する。オブジェクトを持たない）。

```rust
let scene = unity_asset::TextAsset::read(path)?;        // 順序付きの Vec<TextDocument>
for doc in scene.documents() {
    println!("{} {} {}", doc.class_id(), doc.file_id(), doc.type_name());
    let name = doc.val().get("m_Name").and_then(Val::as_str);
}
assert!(scene.fidelity().byte_identical);                // text -> TextAsset -> text
scene.write(other)?;

// `.unity` シーンや `.prefab` の階層を、バンドルパス側のアセンブリコード付きで得る。
let objects = scene.scene_objects();
let refs: Vec<unity_model::scene::TextObject> = objects
    .iter()
    .map(|o| unity_model::scene::TextObject {
        class_id: o.class_id,
        file_id: o.file_id,
        class_name: &o.type_name,
        val: &o.val,
    })
    .collect();
let scene = unity_model::scene::Scene::from_objects(&refs)?;   // 階層、ワールドTRS、コンポーネント
```

**ラウンドトリップが関門である**: `text -> TextAsset -> text` はUnityが書いたどのファイルでもバイト単位で同一になる。各ドキュメントは自分が由来するチャンクを保持してそれをそのまま出力するので、エミッタなら別の綴りにするはずのファイル（シーンは長い `m_Children` リストを全要素で折り返し、prefabは最初の要素で折り返す）でも正確に再現される。そうしたケースは `TextAsset::emitter_fidelity()` が隠さず報告する。ドキュメントを編集すると（`TextDocument::val_mut`、`set_val`）、そのフィールドツリーから書き出されるようになる。

テキストで表現できないものは**推測せず報告する**（`TextAsset::losses()`、ドキュメントごとの `Loss`、`unity yaml parse --json`）: `1` は `bool` か `int`、`1.0` は `f32` か `f64`、全ゼロの文字列はバイトブロブか文字列、`{fileID: 5}` は `PPtr` か素の構造体、`{x: 1, y: 2, z: 3}` は Vector3 か素の構造体、そして `m_TagString: Player` はテキストが定義していないタグを名指す（バンドルはインデックスを持ち、テキストは名前を持つ。組み込みタグについては `m_Tag = Manager::tag_index` が変換する）。綴りも同じ規則に従う: `{fileID: 1, guid: ..., type: 2}` や他の短いフローマッピングはブロックマッピングとして戻り、`00000000000000000000000000000000` は `0` として戻る。Unityのインポータはフローマッピングと同様にブロックマッピングも読むので、編集したアセットも読み込めるが、テキストはUnityのそれと完全に同じ見た目ではなくなる（受け入れテストでは参照を持たないドキュメントだけを編集したので、この綴りの差はUnity上では試していない）。`stripped` ドキュメントはprefabインスタンスのプレースホルダオブジェクトであり、保持されて変更なく書き戻され、class/file id を公開するがフィールドは持たない。未知のclass idは、そのドキュメントとフィールド、そしてリストがその名前を知っていれば `"<name>"` としてのクラス名を保持し（そうでなければidだけ）、何も捨てない。

### フィールド操作 (`unity get`, `unity paths`, `unity set`)

1つのドキュメントの1つのフィールドを、スクリプトやエージェントから読み書きするためのものである。

| コマンド | 内容 |
|---|---|
| `unity get <file> --field P [--path-id N] [--class C] [--json]` | フィールド1つと、その値・kind。パスが存在しなければ終了コード1で終わり、最も近い既存の兄弟を名指す |
| `unity paths <file> [--path-id N] [--class C] [--max-depth D] [--json]` | ドキュメントの全フィールドパス（`--path-id` を付けたときはそのドキュメントのみ、付けなければ全ドキュメント）、リーフとコンテナ、配列は `name[i]` 形式 |
| `unity set <file> --field P --value V [--kind auto\|int\|float\|string\|bool] (--out F \| --in-place) [--force] [--json]` | フィールドを1つ置き換えてファイルを書き戻す |

`--path-id` は、ファイル内に一致するドキュメントがちょうど1つある場合、または一致するドキュメントのうちフィールドを持つものが1つだけの場合に省略できる。それ以外ではエラーが候補を列挙する。`--class` はidか名前を受け付ける。3つのコマンドはテキストアセットを必要とする（バンドルは拒否する: `is a UnityFS bundle: it has no text documents, fields or field paths (a bundle cannot answer this); pass the .prefab/.asset/.unity text asset instead`）。

**パスの文法**: フィールド名は `/`（または `.`）で区切り、配列要素は `[i]` または `.i` で書く。`m_Name`、`m_SavedProperties/m_TexEnvs[0]/first`、`m_Children.2`、`m_Floats`、`m_CorrespondingSourceObject/m_FileID`。先頭・末尾の区切りは不可、空のセグメントも不可。

**参照**は構造体ではなく値である: `--value '{fileID: 2100000, guid: <32 hex>, type: 2}'`、`--value '{fileID: 2100000}'`（メンバの順序は任意、1行に1メンバでもよい — それでもUnityの1行フローマップとして、`fileID` を先頭にして書き出される）。`get` はこれらを `kind: "ref"` と `{"fileID","guid","type"}` で返す。guidは32桁の16進数、typeは整数でなければならず、そうでなければコマンドは拒否して何も書かない。

編集はUnity自身の綴りを保つ: フローマップとシーケンスはフローのまま（`{x: 1, y: 2}`、`{fileID: …, guid: …, type: 2}`、`[]`）、素のスカラーは素のまま、クォートされたものはクォートを保ち、idは桁を保つ（`00000000000000000000000000000000` は `0` にならない）。変わるのは編集した行だけであり、ファイルの他のチャンクはそのまま書き戻される。テキスト方言が本当に表現できないものは隠さず報告する: クォートが必要になった設定済みの文字列、`0` として設定された `-0`、そしてUnityが折り返さずに残した幅の広いフロー項目に対してライタがカラム80を超えて折り返すこと。

**`--json` の形**:

```
get   {"pathId","class","field","kind","value"}
paths {"documents":[{"pathId","class","paths":[...]}]}
set   {"pathId","class","field","old","new","changed":bool,"bytes":N,"documentsChanged":N}
```

`kind` は `bool`、`int`、`uint`、`float`、`string`、`bytes`、`ref`、`object`、`array`、`empty` のいずれかである。`get` のテキスト形式は `GameObject &564584836897337511 m_Name = "empty_a" (string)` になる。テキストの `paths` は、列挙されたドキュメントが複数あるとき、各ブロックを `# <class> &<pathId>` で見出し付けする。

**`set` の規則**

- `--out`（新規ファイル。既存ファイルには `--force` が必要）と `--in-place`（ファイルが書き込み可能でなければ拒否する）は、どちらか一方だけを指定する。値またはパスが拒否されたときは何も書かない。
- 編集はドキュメントのパース済みノードに入るので、ドキュメントはUnity自身の綴りで再出力され、変わる行は編集した行だけになる。ファイル内の他のドキュメントは由来するチャンクからそのまま出力されるため、一切変わりようがない。`crates/unity-cli/tests/cli.rs` はこれをチャンク単位で検証している: `2022/fixture_prefab.prefab` の `m_Name` を1つ編集すると、ちょうど1つのドキュメントのちょうど1行だけが動く。
- `--kind auto`（既定）はフィールドが既に持つkindを維持し、明示的な `--kind` は変換する。構造体や配列はフローリテラルから丸ごと置き換える（`--field m_Materials --value '[]'`、`m_Materials --value '[{fileID: 2100000, guid: ..., type: 2}]'`）。
- 値が既にそうなっていた場合、`set` は `changed: false` と `documentsChanged: 0` を報告する。

**設定できないもの**（大きなエラーになり、kindは暗黙に変わらない）

| ケース | エラー |
|---|---|
| 参照構造体を丸ごと | `it is the reference struct '{fileID: 0}'; the text spells a reference as '{fileID: ...}' or '{fileID, guid, type}', which the field tree reads as 'm_FileID'/'m_PathID', so a reference is read-only for 'set'` |
| 参照構造体のメンバ | `the text spells the enclosing reference as '{fileID: 0}' while the field tree names its members 'm_FileID'/'m_PathID'` |
| バイトブロブ | `it is a byte blob, which the text dialect only spells as a hexadecimal string` |
| `true`/`false` を伴う `--kind int` | `the text dialect spells booleans 0 and 1, so a bool field is an int field here; pass 1 or 0` |
| 整数の綴り（`3`）を伴う `--kind float` | `the text dialect would read it back as an int; write '3.0'` |
| それ以外の `--kind`（`vector`） | `unknown --kind "vector": use auto, int, float, string or bool` |

テキストシーンの受け入れテスト（Unity 2022.3.22f1、batchmode、`urs-v2022` 内のscratch `Assets/unity-rs-check/`、その後削除済み）: crateが書き出した `.prefab`（6オブジェクト、4ボーン、`grid_mesh_skinned` を読むSkinnedMeshRenderer）と、crateが書き出した `.unity` シーン（3ルート、10オブジェクト、MeshRenderer 2つ、ライト1つ）は**エラー0件・警告0件**でインポートされ、すべてのフィールド値が無傷で読み込まれ（ワールド座標 `1,2,3` / `1.5,2,3` / `1.5,2.25,3`、スカイボックス `Default-Skybox`）、インポートされたシーンをUnity自身が書き直した結果はcrateが書いたファイルと**バイト単位で同一**になる。prefabの書き直しはちょうど2行だけ異なる — UnityはルートGameObjectをアセットのファイル名に改名する（`m_Name: fixture_prefab` -> `crate_prefab`）が、これはエディタ自身のprefabでも同じことをする。

フィクスチャの出自: `crates/unity-asset/tests/data/{2019,2022}/` は `/Volumes/D/work/unity-version-diff/<version>/Assets/fixtures/` から取ったUnityが書いたアセット（読み取り専用）で、`fixture_prefab.prefab`、`fixture_material.mat`、`fixture_animator.controller`、`fixture_avatar_mask.mask`、`fixture_rotation.anim`、`fixture_properties.asset` が入っている。それぞれが text -> `TextAsset` -> text のラウンドトリップ後にバイト単位で同一であることが検証され、フィールド値はテストファイル内のテーブルと突き合わせて検証される。
## 2つのアセットの差分（`unity diff`）

```sh
unity diff a.prefab b.prefab
unity diff old.bundle new.bundle --json --max-items 20
unity diff a.mat b.mat --only-changed --class Material
```

* **対応づけ。** ドキュメントは `(path id, class)` で対応づける — テキストアセットでは `&<id>` マーカー、バンドルではオブジェクトテーブルのエントリがそれにあたる。片方にしかないドキュメントは、丸ごと追加または削除として報告する。同じキーが2回現れた場合（1つのバンドルの2つの SerializedFile）は、見つかった順に対応づけ、余った分を追加／削除とする。
* **値レベルであり、テキストレベルではない。** 両側を `Val` として読み、意味で比較するので、同じ値の2つの綴りは等しい: `{fileID: 1}` と `{m_FileID: 0, m_PathID: 1}`、`0` と `0.0` と `-0`、`1` と `1.0`、`1` と `true`（テキスト形式ではフィールドがそのどちらなのか言えない）。フィールドの順序は値ではない。配列はインデックスで比較する。別のファイルへの参照（`guid` を持つもの）はローカルの `PPtr` ではないので、その綴りが持つメンバーとして比較する。
* **フィールドパス** は `unity paths` が出力するもの（`m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture`）を使う。片方にしかないパスは、葉ごとではなく、最も上位のフィールドで丸ごと報告する。
* **バンドル** も同じように、`unity-io` のバンドルリーダーとファイルが持つ型ツリーを通してオブジェクトごとに比較する。バンドルとテキストアセットは拒否する: 両者のドキュメント集合は語彙を共有しない（型ツリーの値と推論されたテキストの値）ため、何も対応づかないからだ。
* **終了コード**: 0 は等しい、1 は異なる、そして使用方法・入力・I/O・内部の失敗に対して通常の 2/3/4/5 — `diff` の慣習に従うので、`unity diff a b && ...` が機能する。
* テキスト出力は、ドキュメントごとに短いヘッダー1行（`SkinnedMeshRenderer &8962456486344264816`、ドキュメントが対応づく順）と、変更ごとにインデントした1行である。色もページャーもない。`--max-items N` はすべてのリストを N エントリに切り詰め、`summary` はすべてを数えたままにし、`"truncated": true` を設定し、テキストモードでは `... 9 more document(s) (--max-items 2)` と表示する。指定しなければ何も切り詰めない。
* `--path-id`、`--class` は両側のドキュメントを選択する（構文は他のコマンドと同じ）。`--only-added`、`--only-removed`、`--only-changed` は1種類の差分だけを残し、そのうえでまだ差分が残っているドキュメントだけを出力する。

```json
{"added":[{"pathId":1,"class":"GameObject"}],"removed":[],
 "documents":[{"pathId":2100000,"class":"Material",
   "changes":[{"field":"serializedVersion","old":6,"new":8}],
   "added":[{"field":"m_Parent","value":{"fileID":0}}],
   "removed":[{"field":"m_ShaderKeywords","value":""}]}],
 "summary":{"documentsAdded":1,"documentsRemoved":0,"documentsChanged":1,
   "fieldsChanged":1,"fieldsAdded":1,"fieldsRemoved":1,"truncated":false}}
```

各リストは最大 `--max-items` エントリまで保持する（`added`/`removed` は片方にしかないドキュメント、`documents` は対応づいたドキュメント）。
### 実例: 2 つの `fixture_prefab.prefab` フィクスチャ

`tests/data/2019/fixture_prefab.prefab` と `tests/data/2022/fixture_prefab.prefab` は同じ prefab（6 GameObject、6 Transform、MeshFilter、MeshRenderer、SkinnedMeshRenderer、4 bones）をそれぞれのエディタが書き出したものだ。これらを直接比較すると次のようになる:

```sh
unity diff crates/unity-asset/tests/data/2019/fixture_prefab.prefab \
           crates/unity-asset/tests/data/2022/fixture_prefab.prefab
--- crates/unity-asset/tests/data/2019/fixture_prefab.prefab
+++ crates/unity-asset/tests/data/2022/fixture_prefab.prefab
- GameObject &270816770842710737
- Transform &7346570344885982224
- GameObject &2169255674435054914
...
+ GameObject &564584836897337511
+ Transform &4862685196660239448
+ GameObject &1184683113564397282
...
```

ドキュメントは 15 個削除、15 個追加で、1 組も対応付けられず、終了コード 1。

**すべての path id が新しい**（数百桁離れている）うえ、2 つのファイルが参照するマテリアルやメッシュの guid も異なるので、1 つも対応付かず 15 個のドキュメントすべてが削除として、そして 15 個が追加として報告される（終了コード 1）。これは path id 粒度で見た正直な答えだ。Unity は 1 つのプロジェクト内で編集している限りオブジェクトの path id を保つが、2 つのフィクスチャは 2 つのプロジェクトで 2 つのエディタが書き出したものなので、2 つのファイルはドキュメントの同一性を 1 つも共有していない。この diff が言うのは「別のファイルだ」ということであって、「何が変わったか」ではない。何が変わったかを知るには id を揃える:

```sh
cp 2019/fixture_prefab.prefab /tmp/a.prefab      # then rewrite each &<id> in /tmp/a.prefab to the
cp 2022/fixture_prefab.prefab /tmp/b.prefab      # 2022 &<id> of the document with the same m_Name
unity diff /tmp/a.prefab /tmp/b.prefab
Transform &1777448046451428445
  + serializedVersion: 2
  + m_ConstrainProportionsScale: 0
  - m_RootOrder: 1
MeshFilter &6754163031488558944
  m_Mesh/guid: "f8ebbe8ed911d2c409b7618e896704d0" -> "be49f584648f4844fbf50d13738909ef"
MeshRenderer &6150892076344937840
  m_Materials[0]/guid: "54c14353f9d75fb46a565c7474da520f" -> "21c673bb45f421749adbdc869fd2ca18"
  + m_StaticShadowCaster: 0
  + m_RayTraceProcedural: 0
  + m_AdditionalVertexStreams: {"fileID":0}
SkinnedMeshRenderer &8962456486344264816
  m_RayTracingMode: 0 -> 3
  m_Materials[0]/guid: "1d1a510b2ff9fea478991a63305d1f30" -> "66392054bb57d5e4f8294a78be8ce872"
  m_Mesh/guid: "f24c50788527b654396647302f4519dd" -> "d8484ad328c031941813dc300af0725e"
  + m_StaticShadowCaster: 0
  + m_RayTraceProcedural: 0
```

`Transform` は 6 個すべてで `serializedVersion: 2` と `m_ConstrainProportionsScale: 0` を得て `m_RootOrder` を失い、レンダラはどれも `m_StaticShadowCaster: 0` と `m_RayTraceProcedural: 0` を得て、MeshRenderer は `m_AdditionalVertexStreams: {fileID: 0}` を得て、SkinnedMeshRenderer の `m_RayTracingMode` は `0 -> 3` に移る。`guid` の行はバージョン差ではない。2 つのプロジェクトが異なるマテリアルとメッシュのアセットを持っているだけだ。

retarget crate が主張する内容と、この diff が示す内容をフィールドごとに対比する（その規則はバンドル向けに書かれているので、ここでは何も変換しない。`yaml_only` のリストはエディタのテキストが何と言っているかを記録するためだけに存在する）:

| `crates/unity-retarget/src/rules/` | 主張 | 揃えたペアへの `unity diff` |
|---|---|---|
| `yaml_only.rs` `Transform` | `m_RootOrder` が消え、`m_ConstrainProportionsScale` が増え、`serializedVersion 2` | `+ serializedVersion: 2`、`+ m_ConstrainProportionsScale: 0`、`- m_RootOrder: N` を 6 個すべての transform で |
| `renderer.rs` 23, 137 | `m_StaticShadowCaster` と `m_RayTraceProcedural` が増える | `+ m_StaticShadowCaster: 0`、`+ m_RayTraceProcedural: 0` |
| `renderer.rs` 23/137 | `m_RayTracingMode` は 0（2019）対 3（2022）、`unverified` と印付け | `m_RayTracingMode: 0 -> 3`（この 2 つのフィクスチャでその印が付いた唯一の組） |
| `yaml_only.rs` `MeshRenderer` | `m_AdditionalVertexStreams` は YAML に、`m_EnlightenVertexStream` はバイナリツリーに | `+ m_AdditionalVertexStreams: {"fileID":0}` |
| `yaml_only.rs` `Material` | `m_Parent`、`m_LockedProperties`、`m_ModifiedSerializedProperties` が増える | 3 つとも `+`、さらに捨てられた `m_ShaderKeywords` に対して `m_ValidKeywords`/`m_InvalidKeywords` |

path id を保つフィクスチャ（`Material &2100000`、`Texture2D &2800000`、`RenderTexture &8400000`、`AnimatorController &9100000`）は助けなしでフィールドレベルの diff が出る。下の Material のペアは、規則が述べている `m_ShaderKeywords` -> `m_ValidKeywords`/`m_InvalidKeywords` と `m_Parent` の変化を示している。実際の 1 回の実行、2019 対 2022 の `mat_standard.mat`:

```sh
$ unity diff crates/unity-asset/tests/data/2019/mat_standard.mat \
               crates/unity-asset/tests/data/2022/mat_standard.mat; echo "exit=$?"
--- crates/unity-asset/tests/data/2019/mat_standard.mat
+++ crates/unity-asset/tests/data/2022/mat_standard.mat
Material &2100000
  serializedVersion: 6 -> 8
  m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture/guid: "f9ae5cff1496e9a4caf0fd98b958692c" -> "3117f353d5c63f14ab0468afde0123e7"
  + m_SavedProperties/m_Ints: []
  + m_Parent: {"fileID":0}
  + m_ModifiedSerializedProperties: 0
  + m_ValidKeywords: []
  + m_InvalidKeywords: []
  + m_LockedProperties: ""
  + m_BuildTextureStacks: []
  - m_ShaderKeywords: ""
exit=1
```

さらに `--json` 付きだと（1 行から整形し直したもの、`summary` は変えていない）:

```json
{"added":[],"removed":[],
 "documents":[{"pathId":2100000,"class":"Material",
   "changes":[{"field":"serializedVersion","old":6,"new":8},
              {"field":"m_SavedProperties/m_TexEnvs[5]/_MainTex/m_Texture/guid",
               "old":"f9ae5cff1496e9a4caf0fd98b958692c",
               "new":"3117f353d5c63f14ab0468afde0123e7"}],
   "added":[{"field":"m_SavedProperties/m_Ints","value":[]},
            {"field":"m_Parent","value":{"fileID":0}},
            {"field":"m_ModifiedSerializedProperties","value":0},
            {"field":"m_ValidKeywords","value":[]},
            {"field":"m_InvalidKeywords","value":[]},
            {"field":"m_LockedProperties","value":""},
            {"field":"m_BuildTextureStacks","value":[]}],
   "removed":[{"field":"m_ShaderKeywords","value":""}]}],
 "summary":{"documentsAdded":0,"documentsRemoved":0,"documentsChanged":1,
   "fieldsChanged":2,"fieldsAdded":7,"fieldsRemoved":1,"truncated":false}}
```

2 つのバンドルも同じように、各 SerializedFile のオブジェクト（`Shader &…`、続いてそのフィールドパス）で比較する。オブジェクトが等しければ `unity diff a.unity3d b.unity3d` は 0 で終わる。バンドルとテキストアセットの比較は拒否され、終了コード 3 と、どんな 2 種類が渡されたかを述べるメッセージが返る。

## モデル API（`unity-model`）

```rust
let bundle = unity_io::Bundle::open("avatar.vrca")?;
let resolver = unity_model::Resolver::new(&bundle);
let scene = unity_model::scene::Scene::build(&resolver)?;       // 階層、ローカル行列 + ワールド行列
for n in &scene.nodes { /* n.path, n.depth, n.world_position, n.components */ }
let skinned = scene.renderer(&resolver, node)?;                  // Option<Renderer>
let mesh: Mesh = resolver.typed(file_index, skinned.mesh.unwrap())?;
let positions = mesh.positions()?;                               // m_VertexData を介したチャネル復号
let png = unity_model::export::texture::texture_png(&resolver, &tex)?;   // .resS + Crunch を含む
let json = unity_model::export::mesh::mesh_json(&mesh)?;         // 中立な JSON
```

どのクラスも `Model::{from_val, to_val}` を実装し、モデル化していないフィールドは `Residual` に保持するので、`to_val(from_val(v))` は `v` を正確に再現する（GameObject、Transform、Mesh、Texture2D、Material、Shader、AnimationClip、Avatar、MeshRenderer/SkinnedMeshRenderer、MeshFilter、Animator、AnimatorController、MonoBehaviour についてサンプルの全オブジェクトで確認済み）。行列は列優先で、OBJ への書き出しは x を反転し巻き方向を反転する（Unity は左手系）。

新しいコマンド（いずれも `--json` を取る。`--out` を取るものは `manifest.json` も書き出す）:

| コマンド | 何をするか |
|---|---|
| `unity scene <input> [--json]` | 階層: ルート -> 子、ローカル TRS、ワールド位置、コンポーネントのクラス、深さヒストグラム（`.unity` シーン、`.prefab`、またはバンドル） |
| `unity textures <bundle> --out DIR [--json]` | Texture2D ごとに 1 枚の PNG（`.resS` ストリームと Crunch を含む）、寸法/フォーマット/元ノードを持つ manifest |
| `unity meshes <bundle> --out DIR [--obj] [--json]` | メッシュごとの中立 JSON（+ `.obj`/`.mtl`）、チャネルレポート、そのメッシュを使うノード |
| `unity materials <input> [--json]` | シェーダ名、型付きプロパティ、解決済み PNG 名を持つテクスチャスロット、使用者（テキストではプロパティと `PPtr` の id、名前は `null` のまま） |
| `unity anims <input> [--json]` | クリップ: バインディング（パスハッシュをシーンに対して解決、クラス）、ストリーム/密/定数のカーブストア |
## `.unitypackage` エクスポート（`/Volumes/D/work/vrchat-rs` へ移動）

`.unitypackage` エクスポート（`vrchat package`、`vrchat package-read`、`vrchat package-unpack`）とアバター rig 解決（`vrchat avatar`、`unity-rig`）は、いまや別リポジトリ `/Volumes/D/work/vrchat-rs` にあり、そこがこれらの crate を path 依存している。`unity-io` とそのパーサ群はここに残る。以下の節はそのパイプラインを説明するもので、そのリファレンスとして残してある。

段階のスコープ: コンテナを構築し参照を結線する。成果物を実 Unity で開くのは後の段階であり、ここでは何も Unity で検証していない。

**コンテナ。** ustar アーカイブの gzip: GUID ごとにディレクトリエントリ `<guid>/`（末尾スラッシュ、モード 0755）とファイル `<guid>/asset`、`<guid>/asset.meta`、`<guid>/pathname`（末尾改行なし）、任意で `<guid>/preview.png`。フォルダは `asset` を持たない。名前は `./` を含まず、uid/gid 0、mtime は単一の固定値（`DEFAULT_MTIME` = 2024-01-01T00:00:00Z）、標準のチェックサム、エントリは GUID 順にソート。gzip ストリームは `flate2`（純 Rust バックエンド）から固定設定で生成する。

**メタ。** `fileFormatVersion: 2`、`guid`、続いて実パッケージのキー順で importer ブロック: `PrefabImporter`（.prefab）、`TextureImporter`（.png: Texture2D からの `sRGBTexture`、`alphaIsTransparency: 1`、`textureFormat: 1`、`textureCompression: 0`）、`mainObjectFileID` 付きの `NativeFormatImporter`（.asset .mat .anim .controller .mask）、`MonoImporter`（.cs）、`DefaultImporter`（フォルダ、`folderAsset: yes`）。いずれも `userData: `、`assetBundleName: `、`assetBundleVariant: ` で終わる。

**アセット集合**（`vrchat package` が書き出すもの）:

| バンドルのオブジェクト | アセット | 主な `fileID` |
|---|---|---|
| 各ルート Transform とその GameObject・子・コンポーネント | `.prefab`、オブジェクトごとに 1 ドキュメント、id = バンドルの path id | オブジェクト自身の id |
| Material | `.mat` | 2100000 |
| Texture2D（デコード可能、2D） | `.png`、`unity-textures` 経由の 8-bit RGBA | 2800000 |
| AnimationClip | `.anim` | 7400000 |
| Mesh | `.asset` | 4300000 |
| Avatar（9000000）、AvatarMask（31900000）、AnimatorController（9100000） | `.asset` / `.mask` / `.controller` | そのクラスについて Unity が固定で用いる id |
| prefab 外の MonoBehaviour（ScriptableObject、StateMachineBehaviour） | `.asset` | 11400000 |
| `Assets/<bundle>` と `Assets/<bundle>/<Class>` | フォルダアセット | - |

**pathname。** `Assets/<bundle name>/<Class>/<name or path id>.<ext>`。`<bundle name>` はバンドルのファイルステム。不正文字（`/ \ : * ? " < > |`、制御文字）は `_` になり、空白とドットは両端で切り詰める。名前が空なら path id を使う。衝突する（大文字小文字を区別しない）pathname には `_<path id>` を付ける。prefab は `Assets/<bundle>/Prefab/` に置かれる。すべての pathname はマニフェストに含まれる。

**GUID。** `sha256(bundle name 00 class 00 key 00)` を v4 GUID の形（version と variant のビットを設定）に整形したもの。`key` は主オブジェクトの 10 進 path id（prefab ではルート Transform、フォルダでは pathname）。同じバンドル名と同じ内容からは同じ GUID が得られ、固定 mtime と gzip 設定によりバイト単位で同一のアーカイブになる。

**参照。** すべての `PPtr` は `Linker` が書き換える: null は `{fileID: 0}` のまま、同一アセット内のターゲットは `{fileID: n}`、別のエクスポート済みアセット内のターゲットは `{fileID: <local id>, guid: <guid>, type: 2}`（インポート対象ファイル、つまりテクスチャ・シェーダ・スクリプトでは `type: 3`）。何も黙って捨てない: ターゲットがエクスポートされていないポインタは `{fileID: 0}` として書かれ、マニフェストで数えられる（クラスペアごとの `droppedReference`）。`--shader-map` のエントリを持たないコンパイル済みシェーダは `missingShader`、スクリプトが `--script-map` にない MonoBehaviour は `unresolvedScript`（アセンブリ、名前空間、クラス）、未知のクラスは理由付きで `rejected` の下に並ぶ。マップファイル: `{"Hidden/lilToon": "<guid>"}` または `{"name": {"guid": "<guid>", "fileID": 4800000}}`。スクリプトのキーは `Assembly:Namespace.Class`、`Namespace.Class`、`Class`。

**マニフェスト**（`--json`）: `bundleName`、`pathnameScheme`、`totals`、クラス別の件数（`total = inPrefab + asAsset + rejected`）、`assets`（guid、pathname、class、bytes、objects）、`references`（null / local / crossAsset / script / shader / dropped とアセット間のエッジ）、`rejected`、`unresolved`（`missingShader`、`unresolvedScript`、`droppedReference`）、`archive`（path、bytes、entries）。

**結果**（このマシン）: `sample_b` は 3330 オブジェクト -> 2440 エントリ（20.3 MiB）、864 オブジェクトが 2 つの prefab に、2428 がアセットとして、38 rejected（20 MonoScript、10 Shader、7 AudioClip、1 AssetBundle）。`sample_a` は 4919 オブジェクト -> 2321 エントリ（193.8 MiB）、2536 が 3 つの prefab に、2308 がアセットとして、75 rejected。

**既知の忠実性のギャップ**（Unity へのインポートには依然これらが要る。いずれも推測では埋めていない）:

- *スクリプト*: スクリプトの GUID は存在しない。すべての VRCSDK コンポーネント（VRCAvatarDescriptor、PhysBone、Contact、constraints、expression menus/parameters、animator-state behaviours）は `m_Script: {fileID: 0}` を持つ MonoBehaviour として書かれ、`unresolvedScript` に並ぶ。プロジェクトの `.cs` の GUID を `--script-map` で与えること（インポートする側のプロジェクトには VRCSDK のインストールが必要）。
- *シェーダ*: コンパイル済みシェーダは `.shader` ソースにはできない。マテリアルは `--shader-map` を通してのみシェーダを参照し、それ以外では `{fileID: 0}` + `missingShader`（そのマテリアルはマゼンタで描画される）。lilToon / poiyomi / カスタムシェーダはプロジェクトから持ってくる必要がある。
- *オーディオ*: AudioClip は変換しない。AudioSource とクリップを指す MonoBehaviour のポインタは落とされる（`droppedReference`）。
- *アニメーション*: AnimationClip（および AnimatorController）はバンドルのランタイム形式で書かれる（`m_Clip` の streamed/dense/constant ストア、エディタ側のカーブリスト `m_FloatCurves`、… は空）。マニフェストはそうしたアセットのそれぞれを `note` で示す。Unity はそれらを再生できないか、再インポート後にのみ再構築するかもしれない。ランタイムカーブをエディタカーブへ戻す変換は行っていない。
- *テクスチャ*: 最初のミップのみを RGBA8 にデコードする（DXT/ASTC のような不可逆形式はデコードして可逆 PNG として保存する。`unity-textures` がデコードできない形式、非 2D テクスチャ、Cubemap/RenderTexture は理由付きで rejected）。
  importer はサンプラ設定を読み戻した既定の 2D ブロックなので、圧縮とプラットフォーム別オーバーライドは再現されない。
- *メッシュ*: Unity 2022.3.22f1 エディタのレイアウトによるネイティブな `.asset` YAML として書かれる（後述の "Unity-2022 layout" を参照）。圧縮された頂点データはバンドル内のまま。`.fbx` はなく、`ModelImporter` の設定もない。
- *Animator ステートマシン*: ステートマシン behaviour はスタンドアロンの `.asset` ドキュメントとしてエクスポートされ、コントローラのステートには埋め込まれない。AnimatorController アセットは型ツリーの形を保つが、Unity は検証されるまでそれを読むのを拒むかもしれない。
- *prefab のメンバでないシーンオブジェクト*（RenderTexture、Cubemap、孤立したコンポーネント）は rejected になる。prefab インスタンスの変更、ネストした prefab、`stripped` ドキュメントは生成しない（バンドルは平坦化された結果を持つ）。
- *プレビュー*: `preview.png` は書かない。
- *Unity では未検証*: エディタにのみ存在するクラス固有のフィールド（`m_PrefabInstance`、`m_CorrespondingSourceObject`、レイアウトのバージョン差）はゼロ／不在として書かれる。インポートは実 Unity で確認する必要がある。

## Unity-2022 レイアウト（移動: `vrchat-rs/crates/unity-export/src/shape`）

最初の実インポート（Unity 2022.3.22f1、エラー 0）で、すべての `Mesh` が頂点数 0 であることが判明した: 16 進のペイロードが `m_DataSize` の*中へ*書かれていた。修正は Unity 自身の出力（`vrchat-rs/crates/unity-export/tests/fixtures/refmesh.asset`、`refprefab.prefab`）と突き合わせて確認した:

- **`TypelessData`** は `Val::Typeless` である。Unity は `<key>: <byte count>` を書き、同じインデントで `_typelessdata: <hex>`（`m_DataSize`）を書く。ペイロードが空なら `<key>: 0` だけを書き、`_typelessdata` 行は出さない（リーダはそれを空の `Typeless` に戻す）。`sample_b` 内の TypelessData フィールドは 2 つしか存在しない: `Mesh.m_VertexData.m_DataSize`（上記の通りの YAML）と `Texture2D.image data`（PNG としてエクスポートされ、YAML にはならない）。`m_StreamData` は素の `{offset, size, path}` 構造体であり、TypelessData ではない。シェーダの blob はエクスポートしない。
- **整数ベクトル** `vector<UInt16/UInt32>`（`m_BoneNameHashes`、`m_VariableBoneCountWeights.m_Data`、`AvatarMask.m_Mask`、…）は 1 本の 16 進文字列、空なら `key: `。`vector<UInt8>`（`m_IndexBuffer`）も同様。MonoBehaviour の配列はリストのまま。
- **再レイアウト**: `reshape` がリファレンスファイルのキー順で、Mesh（`serializedVersion: 11`、`serializedVersion: 2` を持つ submesh エントリ、`m_VertexData` の `serializedVersion: 3`、`m_StreamData` の `serializedVersion: 2`）、GameObject（6、`m_TagString` はランタイムの `m_Tag` から）、Transform（2、`m_ConstrainProportionsScale`、`m_LocalEulerAnglesHint`）、MeshRenderer/SkinnedMeshRenderer（エディタの GI フィールド、SMR は `serializedVersion: 2`）、Animator（Unity が書く通り最初に `serializedVersion: 5`）を再構築する。バンドルにないエディタ専用フィールドには Unity の既定値が入り、置き場所のないバンドル側フィールド（ランタイムのライトマップインデックス、`m_Tag`、…）は落とされる。
- **逸脱**: カスタムタグ（`m_Tag` > 6）は `Untagged` にフォールバックする（プロジェクトの TagManager が要る）。`MeshRenderer`/`MeshFilter` のレイアウトは SMR のレンダラブロックに従っており、リファレンスファイルは入手できなかった。Mesh はバンドルの `m_CompressedMesh` と `m_MeshMetrics` の値を保つ。`m_MeshOptimizationFlags` は既定で 1。
- **Animator controller**: `sample_b` の唯一の Animator は*バンドル内で* `m_Controller: {fileID: 0}` を持つ（VRChat はコントローラをアバターディスクリプタのプレイアブルレイヤに保持する）ので、Unity の `animatorsWithController 0` は損失ではなく忠実な結果である。バンドルがポインタを持つ場合は常に `{fileID, guid, type: 2}` 参照として書かれる。
- テスト: `vrchat-rs/crates/unity-export/tests/shape_diff.rs`（Mesh、SkinnedMeshRenderer、Animator、Transform、GameObject のキー骨格を Unity 作のファイルと比較。`m_DataSize` + `_typelessdata` の長さ検査）と `unity-yaml-bridge/tests/typeless.rs`。

## ゲート

```
cargo build --offline --release
cargo test  --offline --release
cargo clippy --offline --all-targets -- -D warnings
cargo fmt --check
cargo tree -p unity-io      # `codec` も `texture2ddecoder` も出ないこと
```

テストには `/tmp/sm4task` 配下のサンプルバンドル（`sample_a`、`sample_b`、`reference_a`、`reference_b`）が必要で、サンプルを使うテストはそれらが無ければスキップする。

## 検証ノート

- `sample_b` のインベントリは厳密に検査している（3330 オブジェクト、20 クラス）。`sample_a`（4919）と `reference_b`（3216）は失敗 0、末尾バイト 0 でパースできる。
- ノードのバイト列: プロトタイプのバイナリ `vrca-up` には `extract` コマンドがなくノードスライスを書かないため、プロトタイプのコンテナリーダ（`codec::bundle::read_bundle`）にリンクした使い捨てのプログラムで `sample_a` のノードを吐き出した。その SHA-256 とサイズは `crates/unity-io/tests/samples.rs` に固定してあり、このライブラリとバイト単位で一致する。
  テストはさらに 2 回のオープンにまたがる安定性も検査する。
- テキストアセット: `crates/unity-asset/tests/data/{2019,2022}` のすべてのファイル（20 ファイル、206 KB、Unity 2019.4.31f1 と 2022.3.22f1 由来）が `text -> TextAsset -> text` の後にバイト単位で同一であることを検査する。`/Volumes/D/work/unity-yaml-fixtures/unity-authored/refprefab.prefab` の Unity 2022 作の `.prefab` も再現する。
- Unity インポート検査（2022.3.22f1 batchmode、`urs-v2022`）: 6 ファイル —— crate が書いた 3 つとエディタ自身が書いた 3 つ —— がエラー 0、警告 0 でインポートされた。crate の `.unity` とエディタによるその書き直しはバイト単位で同一である。
