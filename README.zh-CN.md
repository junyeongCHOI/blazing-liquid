<p align="center"><img src="assets/banner.svg" alt="blazing-liquid" width="880"></p>

# blazing-liquid

blazing-liquid 是用 Rust 编写的 [Liquid](https://shopify.github.io/liquid/) 模板引擎，支持 Node.js、Bun、浏览器、Python、Go 和 Rust。在 Node.js 中，它的渲染速度是 LiquidJS 的 5.9 倍。它通过了 Shopify [liquid-spec](https://github.com/Shopify/liquid-spec) 的 6,551 项测试，没有运行时依赖。

[English](README.md) | [한국어](README.ko.md) | **简体中文** | [日本語](README.ja.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-dark.svg">
  <img src="assets/benchmark-light.svg" alt="模板渲染时间。blazing-liquid：Rust 4.0 µs，Python 6.7 µs，Bun 9.3 µs，Go 10.2 µs，Node.js 11.6 µs。LiquidJS：Bun 50.8 µs，Node.js 68.6 µs。" width="880">
</picture>

渲染一个模板所需的时间，越短越快。[测量方法](#性能)

## 使用方法

目前尚未发布到 npm、PyPI 和 crates.io，以下命令直接从本仓库安装。`Partials` 和 `Template` 只需创建一次，之后可重复使用。

### Node.js 和 Bun

```bash
npm install github:junyeongCHOI/blazing-liquid
```

```js
import { Partials, Template } from "blazing-liquid";

const partials = new Partials({ card: "<b>{{ product.title }}</b>" });
const template = new Template("{% render 'card' for products as product %}", partials);

template.render({ products: [{ title: "帽子" }] }); // <b>帽子</b>
```

安装后即可通过 WebAssembly 运行。如需更快的原生插件，请克隆仓库并在其中运行 `scripts/node.sh`（需要 Rust），再用 `npm install ./blazing-liquid` 安装，之后包会自动加载它。数据的读取规则与 `JSON.stringify` 相同。

### 浏览器

```html
<script type="module">
  import { Template } from "https://cdn.jsdelivr.net/gh/junyeongCHOI/blazing-liquid@v1.0.6/js/browser.js";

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

需要 Python 3.10 或更高版本，构建时需要 Rust。可直接读取 `dict`、`list`、`tuple`、`str`、`int`、`float`、`bool` 和 `None`。其他对象使用 `__liquid__()` 的返回值；没有该方法时使用 `str()`。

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

需要 cgo。仓库自带适用于 Apple 芯片 macOS 的库。在其他平台上，请先克隆仓库并运行 `scripts/go.sh`。map、slice 和结构体可以直接传入，字段名取自 `liquid` 或 `json` 标签。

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

### 模板的变量列表

`template.variables()`（Go 中为 `template.Variables()`）返回模板可能从数据中读取的变量名，例如可用于在渲染前检查数据。

```js
new Template("{% assign n = price | times: 2 %}{{ name }}: {{ n }}").variables(); // ["price", "name"]
```

模板总是先赋值的变量不在其中，也不会检查局部模板的内容。列表中的 `self` 表示可能读取任意变量，例如 `{{ self[name] }}`。

### 渲染选项

| JavaScript | Python | Go | |
| --- | --- | --- | --- |
| `strict` | `strict` | `Strict` | 遇到第一个渲染错误即失败，不把错误写入输出 |
| `now` | `now` | `Now` | `'now' \| date` 使用的时间 |
| `utcOffset` | `utc_offset` | `Now` 的时区 | 与 UTC 的偏移量（秒） |
| `limits` | `limits` | `Limits` | 输出长度和计算量的上限 |

## 性能

| | 渲染 | 解析 | 二进制大小 |
| --- | ---: | ---: | ---: |
| Rust | 4.0 µs | 7.3 µs | |
| Python 3.14 | 6.7 µs | 7.5 µs | 252 KB |
| Bun 1.4 | 9.3 µs | 9.2 µs | 268 KB |
| Bun 1.4, WebAssembly | 11.3 µs | 11.5 µs | 193 KB |
| Go 1.27 | 10.2 µs | | 710 KB |
| Node.js 22 | 11.6 µs | 9.1 µs | 268 KB |
| Node.js 22, WebAssembly | 12.3 µs | 13.1 µs | 193 KB |
| LiquidJS 10.31, Bun | 50.8 µs | 35.6 µs | |
| LiquidJS 10.31, Node.js | 68.6 µs | 36.0 µs | |

数据为 liquid-spec 中 10 个基准模板在 Apple M5 上的几何平均值。渲染时间包含传递数据的时间，只有 Rust 使用了预先转换为引擎格式的数据。Bun 和 Node.js 未标注 WebAssembly 的结果均使用原生插件。LiquidJS 在其中 6 个模板上的输出略有不同。

在 Node.js 中遍历大型数组时，WebAssembly 可能更快：遍历 1,000 个对象时，插件需要 358 µs，WebAssembly 需要 257 µs。导入 `blazing-liquid/wasm` 即可使用 WebAssembly。

### 内存

| Node.js 22 | 插件 | WebAssembly | LiquidJS 10.31 |
| --- | ---: | ---: | ---: |
| 一个已解析的模板 | 16.2 KB | 19.1 KB | 62.5 KB |
| 每次渲染分配的 JavaScript 堆内存 | 5.3 KB | 6.4 KB | 210 KB |
| 排序并输出 20,000 件商品时的峰值 | 26 MB | 41 MB | 130 MB |

前两行使用基准模板中不含 partial 的 4 个模板测得，源码平均为 3.3 KB。引擎自身的内存位于 JavaScript 堆之外，并在多次渲染之间重复使用，因此未计入第二行。最后一行是渲染 20 次期间整个进程增加的内存，不含商品数据。

## 工作原理

- **紧凑的值**：每个值占 16 字节，直接复制，不使用引用计数。
- **每次渲染一个内存池**：移动指针即可分配内存，渲染结束后一次性释放。
- **提前确定变量位置**：解析时将变量名转换为编号，每处属性访问都会记住上次找到键的位置。
- **只读取所需数据**：数据留在 JavaScript、Python 或 Go 中，引擎只获取模板用到的部分。

## 常见问题

### 它与 Shopify Liquid 兼容吗？

它实现了 Liquid 的核心语言，并通过了全部 6,551 项适用的 liquid-spec 测试。另有 1,005 项测试被跳过，因为它们依赖 Ruby 对象、Shopify 专有的标签和过滤器，或非 UTF-8 字符串。模板以 `strict2` 模式解析，因此 Ruby Liquid 能接受的部分不规范模板会被拒绝。与 Ruby Liquid 不同，名称可以使用任何文字的字母，例如 `{{ 姓名 }}`。

### 它可以替代 LiquidJS 吗？

如果只使用标准标签和过滤器，可以。两者的 API 不同，并且不支持自定义标签和过滤器。

### 渲染用户编写的模板安全吗？

模板无法执行代码或读取文件，但可能消耗大量时间和内存，因此请务必设置 `limits`，并包括 `filterScore`（Python 为 `filter_score`，Go 为 `FilterScore`）：过滤器在中途读取和生成的数据量只受它限制。

### 支持时区吗？

只支持固定的 UTC 偏移量，不计算夏令时。

## 开发

| | 构建 | 测试 |
| --- | --- | --- |
| Rust | `cargo build --release` | `cargo test` |
| JavaScript | `scripts/wasm.sh`, `scripts/node.sh` | `cd js && node --test` |
| Python | `scripts/python.sh` | `python3 python/test.py` |
| Go | `scripts/go.sh` | `cd go && go test .` |
| liquid-spec | `cargo build --release --example spec` | `liquid-spec run spec/adapter.rb` |

构建 WebAssembly 需要 `wasm32-unknown-unknown` 目标和 Binaryen 的 `wasm-opt`。JavaScript 测试会同时检查 WebAssembly 和插件，请先构建两者。

## 许可证

[MIT](LICENSE)
