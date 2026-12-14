# unity-asset

[English](README.en.md) | 日本語

Unity のアセットバンドル(UnityFS)と Unity プロジェクトのテキストアセットを読み書きする Rust ライブラリ群と、`unity-toolkit asset` コマンドです。

クラスごとの決め打ちはしていません。バンドルが自分で持っている型ツリーをたどって値を復元するので、型ツリーさえあれば未知のクラスも読めます。

## 読み取れるもの

- **UnityFS コンテナ**: ヘッダ、ブロック情報、ブロック、ノード。ブロックの圧縮は無圧縮、LZMA、LZ4、LZ4HC に対応し、展開はブロック単位で並列に行います。LZ4 と LZ4HC は同じコーデックで、ファイル上のラベルだけが違います。
- **SerializedFile**: ヘッダ、オブジェクト表、外部参照、型テーブル、型ツリー。
- **任意のオブジェクト**: 型ツリーをたどって中立な値の木(`Val`)にします。
- **テキストアセット**: `.unity` `.prefab` `.asset` `.mat` `.anim` `.controller` `.mask` `.overrideController` `.physicMaterial` `.renderTexture`。取り込み用の `.meta` は中身そのままに保持します。
- **`.unitypackage`**: gzip された ustar アーカイブ。GUID ごとのディレクトリ(`asset`、`asset.meta`、`pathname`、任意の `preview.png`)を読み書きします。CLI にサブコマンドはなく、ライブラリ(`unity-asset-package` クレート)から使います。
- **テクスチャ**: `Texture2D` を RGBA8 にデコードします。扱う形式は RGBA32/ARGB32/BGRA32/RGB24/Alpha8/R8/R16/RG16/RGB565/RGBA4444 などの無圧縮系、BC1〜BC7、ASTC(4x4〜12x12)、ETC1/ETC2、EAC、PVRTC 2bpp/4bpp、ATC、Unity の Crunch 圧縮(DXT1/DXT5)、半精度と浮動小数点の形式です。ストリーミングされたテクスチャ(`.resS`)も解決します。
- **シェーダ**: コンパイル済み `DXBC` コンテナと D3D10/SM4 命令列を、GPU も外部のディスアセンブラも使わずに読みます。
- **メッシュ**: 頂点ストリームと索引バッファを `Mesh` オブジェクトから取り出します。

壊れた入力はエラーを返し、パニックしません。`UnityWeb` と `UnityRaw` は明確なメッセージで拒否します。

## 書き出せるもの

- **バンドルの再パック**: 読み込んだ `Bundle` を再シリアライズし、指定した圧縮(無圧縮、LZ4、LZMA)で書き戻します。変更した値だけを差し替える `Bundle::edit` もあります。
- **SerializedFile と UnityFS の書き手**: `Bundle::to_bytes` / `Bundle::write` と `WriteOptions`。ノードのバイト列は元のバンドルと同じになります。ブロック表が圧縮で小さくならないときの扱いは `WriteOptions::stored_table` で選べます(既定の `StoredTable::Allow` は生のまま書く、`Never` は圧縮したまま書いて大きくなったらエラー)。
- **テキストアセット**: 読んだファイルをそのまま書き戻します(`text → TextAsset → text` がバイト一致)。1 つのフィールドを書き換えて保存することもできます。
- **バージョン変換の結果**: 2019.4 / 2022.3 の相互変換と、2022.3 から 6000.0(`unity-toolkit asset retarget`)。
- **`.unitypackage`**: 内容だけから決まる決定的なバイト列を書き出します(GUID 順、固定の mtime、uid/gid 0)。
- **画像とメッシュ**: テクスチャを PNG、メッシュを中立 JSON と OBJ/MTL にします。

編集していない部分はそのまま残す方針です。テキストアセットは読んだチャンクをそのまま書き戻し、バンドルは編集した値だけを差し替えて再シリアライズします。

## クレート構成

| クレート | 役割 |
|---|---|
| `unity-asset-io` | UnityFS コンテナと SerializedFile の読み書き。型ツリーをたどって `Val` を作り、`Val` をバイト列に戻す |
| `unity-asset-model` | `Val` の上に載る型付きクラス層。`Resolver` による参照解決、シーングラフ、メッシュ/テクスチャ/マテリアルの書き出し |
| `unity-asset-textures` | テクスチャ形式から RGBA8 へのデコード(行は Unity のメモリ順、つまり下から) |
| `unity-asset-yaml` | Unity のテキスト YAML の読み書き。文書順と字面を保ちます |
| `unity-asset-yaml-bridge` | `Val` と YAML ノードの相互変換 |
| `unity-asset` | テキストアセットを文書の並びとして読み書き。フィールド編集と `diff` もここ |
| `unity-asset-package` | `.unitypackage` の読み書き。tar も gzip も自前で扱います |
| `unity-asset-codec` | DXBC シェーダバイトコードとメッシュバッファの補助 |
| `unity-asset-retarget` | 2019.4 / 2022.3 の相互変換、2022.3 から 6000.0、および一致検査 |
| `unity-asset-rig` | humanoid のボーン名と `m_TOS` をシーングラフのノードに解決する |
| `unity-asset-restore` | バンドルを `.unitypackage` に書き出す(プレハブ、マテリアル、テクスチャ、クリップ、メッシュ、GUID の配線)。API は feature `export` の後ろにあり、既定では無効 |
| `unity-toolkit-cli`（リポジトリ直下 `crates/`） | `unity-toolkit asset` サブコマンド（旧 `unity-asset` バイナリ） |

`unity-asset-rig` と `unity-asset-restore` は `vrchat-toolkit` から移ってきたものです(旧 `unity-export` → `unity-extract`)。VRChat 専用の `unity-asset-vrc`(エクスプレッションメニュー)は `vrchat-toolkit` の `vrchat-toolkit-vrc` に移しました。`unity-asset-restore` の API は feature `export`(ほかに `json`、`trivial`、`tables`)の後ろにあり、既定では無効です。`unity-toolkit asset` と `vrchat` は `features = ["export"]` 付きで読むので、どちらのバイナリでも `package` / `restore` が使えます。

`unity-asset-restore` が使う対応表はリポジトリ直下の `data/` にあります(`shader-map.json` 299 件、`script-map.json` 35 件)。VRChat 固有の行はここには置かず、`vrchat-toolkit` の `data/` にあります(`vrchat-toolkit-restore` が重ねます)。

`unity-asset-io` は純粋なパーサのままです。テクスチャのデコーダにも、特定の製品を知るコードにも依存しません。クラスの意味を知るのは `unity-asset-model` から上です。

## CLI

`unity-toolkit asset` のサブコマンド名にハイフンは使いません。動詞が必要なものだけ入れ子にします。

| コマンド | すること |
|---|---|
| `unity-toolkit asset info <BUNDLE>...` | ノード、SerializedFile の数、Unity バージョン、クラスの内訳 |
| `unity-toolkit asset ls <BUNDLE>` | オブジェクトの一覧(ファイル、パス ID、クラス、名前) |
| `unity-toolkit asset tree <BUNDLE> --class <C>` | クラスの型ツリー |
| `unity-toolkit asset peek <BUNDLE> --class <C>` | 1 つのオブジェクトのフィールド木 |
| `unity-toolkit asset formats <BUNDLE>` | `Texture2D` の幅・高さ・形式・ミップ数のヒストグラム(常に JSON) |
| `unity-toolkit asset objects <BUNDLE> [--out <DIR>]` | クラスごとに `objects.json`(既定 `output/`) |
| `unity-toolkit asset extract <BUNDLE> [--out <DIR>]` | SerializedFile のノードとリソースノードを、マニフェストと一緒に書き出す(既定 `output/`) |
| `unity-toolkit asset package <BUNDLE>` | バンドルを `.unitypackage` に戻す(既定 `output.unitypackage`)。`--assets-dir [DIR]` でプロジェクトツリーも書く(DIR を省くと `output`)。`--shader-map` / `--script-map` は同梱の表に合成する(同じ名前は指定した方が勝つ) |
| `unity-toolkit asset bundle write <IN> <OUT>` | 読み直して再シリアライズし、再圧縮する。ノード表とハッシュを表示 |
| `unity-toolkit asset bundle delete <IN> --path-id <ID>...` | オブジェクトを消し、それを指す PPtr を 0/0 にする。`--file` で対象の SerializedFile、`--replace FILE_ID,PATH_ID` で書き込む値(既定は `0,0`)、`--out` で出力先(既定は `output.unity3d`)、`--compression` は none/lz4/lzma |
| `unity-toolkit asset bundle roundtrip <BUNDLE>` | 書いて読み直し、ノードとオブジェクトが一致するか報告 |
| `unity-toolkit asset retarget <IN> <OUT> --to <V>` | 別の Unity バージョンに変換する |
| `unity-toolkit asset retarget check <BUNDLE> --at <V>` | 変換せず、対象バージョンと合わない箇所を報告する |
| `unity-toolkit asset scene <BUNDLE>` | GameObject の階層。ローカル TRS、ワールド座標、コンポーネント、深さの分布 |
| `unity-toolkit asset textures <BUNDLE> [--out <DIR>]` | すべての `Texture2D` を PNG にし、マニフェストを書く(既定 `output/`) |
| `unity-toolkit asset meshes <BUNDLE> [--out <DIR>]` | メッシュを中立 JSON に(`--obj` で OBJ/MTL も)(既定 `output/`) |
| `unity-toolkit asset materials <BUNDLE>` | マテリアル。シェーダ、型付きプロパティ、解決したテクスチャ |
| `unity-toolkit asset anims <BUNDLE>` | `AnimationClip` のバインディング、クラス、カーブの格納先 |
| `unity-toolkit asset yaml <BUNDLE> --out <DIR>` | すべてのオブジェクトを `<ClassId>_<pathId>.asset` として書き出す |
| `unity-toolkit asset yaml parse <FILE>` | テキストアセットの文書を一覧またはダンプする |
| `unity-toolkit asset get <FILE> --field <P>` | 1 つのフィールドの値と種類 |
| `unity-toolkit asset paths <FILE>` | テキスト文書のフィールドパスの一覧(読める場所と書ける場所) |
| `unity-toolkit asset set <FILE> --field <P> --value <V>` | 1 つのフィールドを置き換えて書き戻す |
| `unity-toolkit asset map <INPUTS>...` | フォルダ(エディタで開いている `Assets`)、`.unitypackage`、`.zip`(`-` は標準入力の `.unitypackage`)から `shader-map.json` と `script-map.json` を作る。**同梱の表に重ねる**のが既定で、`--shader-map` / `--script-map` で代わりの土台を渡せる(同じ名前は新しく読んだ方が勝つ)。`--out` で出力先(既定は `output`) |
| `unity-toolkit asset diff <A> <B>` | 2 つのアセットを文書ごとに比べる |

グローバルなフラグは 2 つです。

- `--json`: 標準出力に JSON を 1 つだけ書きます。サブコマンドの前でも後ろでも構いません。
- `--as-kind <bundle|text>`: すべての入力を、名前ではなく指定した種類として読みます。

`.rar` は読めません(`unrar x` / `7z x` で展開してからフォルダを渡します)。シェーダの名前は `.shader` の
`Shader "..."`、スクリプトの名前は `.cs` の `namespace` とクラスから取り、GUID は隣の `.meta` の
`guid:` から取ります。同じ名前で GUID が違うものが出たら先に見た方を残し、件数を報告します。

## 出力の約束

- 標準出力はデータ専用です。`--json` なら JSON を 1 つ、`--out -` なら生成したファイルの中身を書きます。
- 人が読む行はすべて標準エラーに出ます。
- `--json` で失敗したときは、標準出力が `{"error":"please read stderr"}`、標準エラーが `kind`、`command`、(あれば)`hint` を持つエラーオブジェクトになります。

終了コードは次のとおりです。

| コード | 意味 |
|---|---|
| 0 | 成功 |
| 1 | `unity-toolkit asset diff` で 2 つのアセットが違う |
| 2 | 使い方の誤り(フラグの値、引数の組み合わせ) |
| 3 | 入力が読めない、またはそのコマンドに合わない |
| 4 | 出力を書けなかった |
| 5 | 内部の矛盾 |

## 入力の種類

入力の種類は拡張子で決まります。

- テキストアセット: `.unity` `.prefab` `.asset` `.mat` `.anim` `.controller` `.mask` `.overrideController` `.physicMaterial` `.renderTexture` `.meta`
- バンドル: `.unity3d` `.bundle` `.vrca` `.bytes` `.ab`

それ以外の拡張子は中身で判定します。先頭が `%YAML` ならテキスト、そうでなければバンドルです。`-`(標準入力)、名前付きパイプ、`/dev/fd/N` も入力にでき、判定できないときは `--as-kind` で指定します。

## 使い方の例

```bash
# バンドルの中身を知る
unity-toolkit asset info avatar.vrca
unity-toolkit asset ls avatar.vrca --class 28 --limit 20

# テクスチャとメッシュを取り出す
unity-toolkit asset textures avatar.vrca --out out/tex
unity-toolkit asset meshes avatar.vrca --out out/mesh --obj

# テキストアセットの 1 フィールドを読んで書き換える
unity-toolkit asset paths Assets/Scenes/Main.unity --class GameObject
unity-toolkit asset get Assets/Scenes/Main.unity --field m_Name
unity-toolkit asset set Assets/Scenes/Main.unity --field m_Name --value Cube2 --out /tmp/Main.unity

# 2 つの版の違いを見る(違えば終了コード 1)
unity-toolkit asset diff old/Main.unity new/Main.unity --only-changed

# バンドルを書き直し、往復を確かめる
unity-toolkit asset bundle write in.bundle out.bundle --compression lz4
unity-toolkit asset bundle roundtrip out.bundle

# 2022.3 のバンドルを 2019.4 に変換し、捨てた項目を Markdown で残す
unity-toolkit asset retarget in2022.bundle out2019.bundle --to 2019.4 --report drops.md
```

## ライブラリとして使う

```rust
let bundle = unity_asset_io::Bundle::open("avatar.vrca")?;      // UnityFS のみ
for file in bundle.files() {
    for obj in file.objects() {
        let tree = file.type_tree(obj.class_id);          // Option<&TypeTree>
        let val = file.read_object(obj)?;                 // Val(汎用のフィールド木)
        println!("{} {}", obj.path_id, val.get("m_Name").is_some());
    }
}
let blob = bundle.resource("CAB-xxxx.resS");               // Option<&[u8]>
```

バンドルを書き換えるときは、値の木を作り直して差し替えます。

```rust
let mut bundle = unity_asset_io::Bundle::open("in.bundle")?;
let file = &bundle.files()[0];
let mut val = file.object(path_id).unwrap().read_val()?;
// val を書き換える
bundle.edit(&[unity_asset_io::Edit::value(0, path_id, val)])?;   // (ファイル番号, パス ID, 新しい Val)
bundle.write("out.bundle", &unity_asset_io::WriteOptions::like(&bundle))?;
```

## テキストアセットとフィールド操作

テキストアセットは、バンドルが持っているのと同じオブジェクトの YAML 版です。`unity-asset` は 1 つのファイルを順序を保った文書の並びとして読み、クラス ID、ファイル ID、クラス名、型付きのフィールド木を保持します。

```rust
let asset = unity_asset::TextAsset::read("Assets/Scenes/Main.unity")?;
for doc in asset.documents() {
    println!("{} {} {}", doc.class_id(), doc.file_id(), doc.type_name());
}
assert!(asset.fidelity().byte_identical);   // text -> TextAsset -> text
```

**往復がそのまま合格条件です。** Unity が書いたファイルは `text → TextAsset → text` でバイト一致します。各文書は元のチャンクを覚えていて、そのまま返すので、字面の違う書き方(シーンは長い `m_Children` を要素ごとに折り返し、プレハブは最初の要素だけで折り返す)も再現できます。エディタが違う字面を選ぶ場合は `TextAsset::emitter_fidelity()` が報告します。文書を編集すると、以後はフィールド木から書きます。

テキストで表せない情報は、推測せずに報告します(`TextAsset::losses()`、`unity-toolkit asset yaml parse --json`)。たとえば `1` が `bool` か `int` か、`1.0` が `f32` か `f64` か、`{fileID: 5}` が `PPtr` か単なる構造体かは、テキストだけでは決まりません。`stripped` の文書(プレハブインスタンスのプレースホルダ)はそのまま保持します。未知のクラス ID の文書も、フィールドもクラス名も捨てません。

`unity-toolkit asset get`、`unity-toolkit asset paths`、`unity-toolkit asset set` は、1 つの文書の 1 つのフィールドを読み書きします。

```bash
unity-toolkit asset get Main.unity --field m_Name --path-id 1234 --json
unity-toolkit asset paths Main.unity --class GameObject --max-depth 3
unity-toolkit asset set Main.unity --field m_Name --value Cube2 --in-place
```

`--path-id` は、条件に合う文書が 1 つだけのときは省略できます。`unity-toolkit asset set` は編集した文書だけを書き直し、ほかの文書は読んだバイト列のまま書き戻します。`--kind auto|int|float|string|bool` で値の読み方を決められます。

## diff

`unity-toolkit asset diff` は 2 つのアセットを、`(パス ID, クラス)` で対応づけた文書ごとに比べます。比べるのはテキストではなく値なので、同じ値を別の書き方でしたもの(`{fileID: 1}` と `{m_FileID: 0, m_PathID: 1}`、`0` と `-0`、`1` と `true`)は同じとみなします。両側ともテキストアセットか、両側ともバンドルである必要があります。違いがあれば終了コード 1 です。

`--only-added`、`--only-removed`、`--only-changed`、`--path-id`、`--max-items` で絞り込めます。

## Unity バージョンの変換

`unity-asset-retarget` はバンドルを 2019.4 と 2022.3 の間で変換します。6000.0 へは 2022.3 からの 1 段だけを行います(2019.4 から直接は拒否します)。クラス ID ごとのルール表を 2019 → 2022 の向きに書き、どちらの向きにも適用します。変換では値、型ツリー、SerializedFile のヘッダ、UnityFS コンテナの順に作り直し、対象バージョンの型ツリーで符号化します。

- 入力は読み取り専用です。結果は必ず新しいパスに書きます。既にある出力を上書きするには `--force` が要ります。
- 素材のキーワード、アニメーションのストリーム数、`RenderTexture` の深度形式など、1 フィールドの操作では済まない変換は専用の処理で行います。
- ルール表が「変換できない」としているクラス(Shader)は、対象の型ツリーの形で、残せたフィールドだけを書き直します。
- 捨てた項目は `--report <PATH>` で Markdown として残せます。JSON でも同じ内容が取れます。
- `unity-toolkit asset retarget check` は、変換せずに、バージョンと合わないオブジェクト、`serializedVersion`、コンテナのヘッダを列挙します。

### 6000.0 への変換

実物の Unity 6 バンドル(200.2 MiB の `.vrca`、UnityFS v8、コンテナのヘッダは `6000.0.67f1-DWR`)で測った分だけを実装しています。変換先に選べるのは `2019.4`、`2022.3`、`6000.0` の 3 つだけです。

- 6000.0 の型ツリーは、そのバンドルから取り出した 20 クラスを `crates/unity-asset-retarget/data/trees/6000/*.bin` に置いています(2019 / 2022 と同じ形式)。作り直すには `cargo run -p unity-asset-retarget --example gen_trees6 -- <bundle> data/trees/6000`
- そのバンドルの SerializedFile のヘッダは `2022.3.22f1` で、型ツリーも中身も 2022.3 の編集機が書いたものでした。そのため値の変化は測れず、6000.0 への変換で書き換えるのは SerializedFile の `unityVersion` とコンテナのヘッダだけです(値はそのまま持ち越し、型ツリーは測ったものに差し替え)。
- 型ツリーを測っていないクラス(`MonoBehaviour` などのスクリプト型)は、`check` が**不明**として名指しし、変換は警告 1 行でそのオブジェクトのバイトをそのまま残します。黙って通すことはしません。
- `check` は、解析できたクラスを「一致 / 変換で直せる / 不明」に分けて数を出します。

## テスト

```bash
cargo test --workspace
```

313 個のテストがあります。内訳は、各クレートの単体テストと、実際のサンプルバンドルを使う統合テストです。

- `crates/unity-asset/tests/data/{2019,2022}` のテキストアセット 20 ファイル(252 KB)が、往復でバイト一致することを確かめます。
- `crates/unity-asset-yaml/tests/fixtures` の 13 ファイルで、パーサと書き手の往復と壊れた入力の扱いを確かめます。
- `crates/unity-asset-retarget/tests/data/uncompressed/{2019,2022}.bundle` で変換の往復と、入力が書き換わらないことを確かめます。
- `crates/unity-asset-io/tests/data/unity6-hana-types.vrca`(106 KiB)は、実物の Unity 6 バンドル(200.2 MiB、UnityFS v8、ヘッダ `6000.0.67f1-DWR`)からオブジェクトと資源ノードを落としたメタデータだけのフィクスチャです。SerializedFile version 22 のヘッダ、42 個の型ツリー、書き戻しの一致を `tests/unity6_real.rs` と `crates/unity-asset-retarget/tests/unity6.rs` で確かめます。作り直しは `cargo run -p unity-asset-io --example make_unity6_fixture -- <bundle> <out>`
- 実サンプルは `/tmp/sm4task` に置いてある前提です(`sample_a.bundle`、`sample_b.bundle`、`reference_b.bundle`)。無い環境では、そのテストはメッセージを 1 行出して飛ばします。

`sample_b.bundle` は 3330 オブジェクト、20 クラスという内訳まで固定して検査しています。

## 開発

```bash
cargo build --release
cargo test --release
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

`unity-asset-io` がテクスチャのデコーダに依存していないことは `cargo tree -p unity-asset-io` で確かめられます。

## ライセンス

MIT。
