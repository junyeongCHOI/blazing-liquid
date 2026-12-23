<p align="center"><img src="assets/banner.svg" alt="blazing-liquid" width="880"></p>

# blazing-liquid

blazing-liquid は Rust で書かれた [Liquid](https://shopify.github.io/liquid/) テンプレートエンジンです。Node.js、Bun、ブラウザ、Python、Go、Rust で使えます。Node.js でのレンダリングは LiquidJS の 5.9 倍速く、Shopify の [liquid-spec](https://github.com/Shopify/liquid-spec) のテスト 6,551 件に合格しています。実行時の依存関係はありません。

[English](README.md) | [한국어](README.ko.md) | [简体中文](README.zh-CN.md) | **日本語**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-dark.svg">
  <img src="assets/benchmark-light.svg" alt="テンプレートのレンダリング時間。blazing-liquid：Rust 4.0 µs、Python 6.7 µs、Bun 9.3 µs、Go 10.2 µs、Node.js 11.6 µs。LiquidJS：Bun 50.8 µs、Node.js 68.6 µs。" width="880">
</picture>

テンプレート 1 つのレンダリングにかかる時間です。短いほど高速です。[測定方法](#性能)

## 使い方

npm、PyPI、crates.io にはまだ公開していないため、以下のコマンドはこのリポジトリからインストールします。`Partials` と `Template` は一度作成したら再利用してください。

### Node.js と Bun

```bash
npm install github:junyeongCHOI/blazing-liquid
```

```js
import { Partials, Template } from "blazing-liquid";

const partials = new Partials({ card: "<b>{{ product.title }}</b>" });
const template = new Template("{% render 'card' for products as product %}", partials);

template.render({ products: [{ title: "帽子" }] }); // <b>帽子</b>
```

インストールすると、すぐに WebAssembly で動作します。より高速なネイティブアドオンを使うには、リポジトリをクローンして `scripts/node.sh` を実行し（Rust が必要です）、`npm install ./blazing-liquid` でインストールしてください。ビルドしたアドオンは自動で読み込まれます。値は `JSON.stringify` と同じ規則で読み取ります。

### ブラウザ

```html
<script type="module">
  import { Template } from "https://cdn.jsdelivr.net/gh/junyeongCHOI/blazing-liquid@v1.1.0/js/browser.js";

  document.body.textContent = new Template("Hello {{ name }}!").render({ name: "Liquid" });
</script>
```

### Python

```bash
pip install "git+https://github.com/junyeongCHOI/blazing-liquid#subdirectory=python"
```

```python
from blazing_liquid import Partials, Template

partials = Partials({"card": "<b>{{ product.title }}</b>"})
template = Template("{% render 'card' for products as product %}", partials)

template.render({"products": [{"title": "帽子"}]})  # <b>帽子</b>
```

Python 3.10 以降と、ビルド用の Rust が必要です。`dict`、`list`、`tuple`、`str`、`int`、`float`、`bool`、`None` を直接読み取ります。その他のオブジェクトには `__liquid__()` の戻り値を使い、このメソッドがなければ `str()` を使います。

### Go

```bash
go get github.com/junyeongCHOI/blazing-liquid/go@main
```

```go
import liquid "github.com/junyeongCHOI/blazing-liquid/go"

partials, err := liquid.NewPartials(map[string]string{"card": "<b>{{ product.title }}</b>"})
template, err := liquid.Parse("{% render 'card' for products as product %}", partials)
out, err := template.Render(map[string]any{
	"products": []map[string]string{{"title": "帽子"}},
}, nil)
```

cgo が必要です。Apple シリコン搭載 macOS 用のライブラリは同梱しています。ほかのプラットフォームでは、リポジトリをクローンして先に `scripts/go.sh` を実行してください。マップ、スライス、構造体をそのまま渡せます。フィールド名には `liquid` または `json` タグを使います。

### Rust

```bash
cargo add blazing-liquid --git https://github.com/junyeongCHOI/blazing-liquid
```

```rust
use blazing_liquid::{Arena, Options, Template};

let template = Template::parse("Hello {{ name | upcase }}!")?;
let arena = Arena::new();
let data = arena.json(r#"{"name": "world"}"#).expect("valid JSON");

template.render(&arena, data, &Options::default())?; // Hello WORLD!
```

### テンプレートの変数一覧

`template.variables()`（Go では `template.Variables()`）は、テンプレートがデータから読み取る可能性のある変数の名前を返します。レンダリング前のデータの確認などに使えます。

```js
new Template("{% assign n = price | times: 2 %}{{ name }}: {{ n }}").variables(); // ["price", "name"]
```

テンプレートが必ず先に値を設定する変数は含まれず、パーシャルの中は調べません。一覧の `self` は、`{{ self[name] }}` のように任意の変数を読み取りうることを表します。

### レンダリングオプション

| JavaScript | Python | Go | |
| --- | --- | --- | --- |
| `strict` | `strict` | `Strict` | エラーを出力に書き込まず、最初のエラーで失敗する |
| `now` | `now` | `Now` | `'now' \| date` で使う時刻 |
| `utcOffset` | `utc_offset` | `Now` のタイムゾーン | UTC との差（秒） |
| `limits` | `limits` | `Limits` | 出力の長さと処理量の上限 |

## 性能

| | レンダリング | パース | バイナリ |
| --- | ---: | ---: | ---: |
| Rust | 4.0 µs | 7.3 µs | |
| Python 3.14 | 6.7 µs | 7.5 µs | 269 KB |
| Bun 1.4 | 9.3 µs | 9.2 µs | 285 KB |
| Bun 1.4, WebAssembly | 11.3 µs | 11.5 µs | 195 KB |
| Go 1.27 | 10.2 µs | | 712 KB |
| Node.js 22 | 11.6 µs | 9.1 µs | 285 KB |
| Node.js 22, WebAssembly | 12.3 µs | 13.1 µs | 195 KB |
| LiquidJS 10.31, Bun | 50.8 µs | 35.6 µs | |
| LiquidJS 10.31, Node.js | 68.6 µs | 36.0 µs | |

liquid-spec のベンチマーク用テンプレート 10 個を Apple M5 で測定した幾何平均です。レンダリング時間にはデータの受け渡しも含みます。Rust だけは、エンジンの形式に変換済みのデータを使っています。Bun と Node.js は、WebAssembly と記載がない限りネイティブアドオンでの結果です。LiquidJS は 10 個中 6 個で出力がわずかに異なります。

Node.js で大きな配列をループするテンプレートでは、WebAssembly のほうが速いことがあります。1,000 個のオブジェクトをループすると、アドオンは 358 µs、WebAssembly は 257 µs でした。`blazing-liquid/wasm` をインポートすると WebAssembly を使います。

### メモリ

| Node.js 22 | アドオン | WebAssembly | LiquidJS 10.31 |
| --- | ---: | ---: | ---: |
| パース済みテンプレート 1 つ | 16.2 KB | 19.1 KB | 62.5 KB |
| 1 回のレンダリングで割り当てる JavaScript ヒープ | 5.3 KB | 6.4 KB | 210 KB |
| 商品 20,000 件を並べ替えて出力するときの最大使用量 | 26 MB | 41 MB | 130 MB |

最初の 2 行は、ベンチマーク用テンプレートのうち partial を使わない 4 個で測定しました。ソースは平均 3.3 KB です。エンジン自身のメモリは JavaScript ヒープの外にあり、次のレンダリングで再利用するため、2 行目には含めていません。最後の行は、20 回レンダリングする間にプロセス全体で増えた量で、商品データは含みません。

## 仕組み

- **小さな値**：すべての値は 16 バイトです。参照カウントを使わず、そのままコピーします。
- **レンダリングごとに 1 つのアリーナ**：ポインタを進めてメモリを割り当て、終了時にまとめて解放します。
- **変数の位置を先に決定**：変数名はパース時に番号へ変換します。プロパティを読む箇所ごとに、キーが見つかった位置を記憶します。
- **必要なデータだけを取得**：データは JavaScript、Python、Go 側に置いたまま、テンプレートが読む部分だけを取得します。

## よくある質問

### Shopify Liquid と互換性がありますか？

コア言語を実装しており、対象となる liquid-spec のテスト 6,551 件すべてに合格しています。Ruby オブジェクト、Shopify 独自のタグやフィルター、UTF-8 以外の文字列を必要とする 1,005 件はスキップしています。`strict2` モードでパースするため、Ruby 版 Liquid が受け付ける不正なテンプレートの一部は拒否します。Ruby 版 Liquid と違い、`{{ 名前 }}` のように日本語などあらゆる文字の名前を使えます。

### LiquidJS の代わりに使えますか？

標準のタグとフィルターだけを使う場合は可能です。API は異なり、カスタムタグとカスタムフィルターには対応していません。

### ユーザーが書いたテンプレートをレンダリングしても安全ですか？

テンプレートからコードを実行したり、ファイルを読み取ったりすることはできません。ただし、時間やメモリを大量に使う可能性があるため、必ず `limits` を指定してください。フィルターが途中で読み取って生成する量は `filterScore`(Python では `filter_score`、Go では `FilterScore`)でしか制限されないため、これも指定してください。

### タイムゾーンに対応していますか？

固定の UTC オフセットにのみ対応しています。夏時間は計算しません。

## 開発

| | ビルド | テスト |
| --- | --- | --- |
| Rust | `cargo build --release` | `cargo test` |
| JavaScript | `scripts/wasm.sh`, `scripts/node.sh` | `cd js && node --test` |
| Python | `scripts/python.sh` | `python3 python/test.py` |
| Go | `scripts/go.sh` | `cd go && go test .` |
| liquid-spec | `cargo build --release --example spec` | `liquid-spec run spec/adapter.rb` |

WebAssembly のビルドには `wasm32-unknown-unknown` ターゲットと Binaryen の `wasm-opt` が必要です。JavaScript のテストは WebAssembly とアドオンの両方を検査するため、先に両方をビルドしてください。

## ライセンス

[MIT](LICENSE)
