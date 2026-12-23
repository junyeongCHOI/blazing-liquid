<p align="center"><img src="assets/banner.svg" alt="blazing-liquid" width="880"></p>

# blazing-liquid

blazing-liquid is a [Liquid](https://shopify.github.io/liquid/) template engine written in Rust for Node.js, Bun, browsers, Python, Go and Rust. It renders 5.9 times faster than LiquidJS in Node.js, passes 6,551 tests from Shopify's [liquid-spec](https://github.com/Shopify/liquid-spec) and has no runtime dependencies.

**English** | [한국어](README.ko.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-dark.svg">
  <img src="assets/benchmark-light.svg" alt="Time to render a template. blazing-liquid: Rust 4.0 µs, Python 6.7 µs, Bun 9.3 µs, Go 10.2 µs, Node.js 11.6 µs. LiquidJS: Bun 50.8 µs, Node.js 68.6 µs." width="880">
</picture>

Time to render one template. Shorter is better. [How this was measured](#performance)

## Usage

The packages are not on npm, PyPI or crates.io yet, so these commands install from this repository. Create `Partials` and `Template` once and reuse them.

### Node.js and Bun

```bash
npm install github:junyeongCHOI/blazing-liquid
```

```js
import { Partials, Template } from "blazing-liquid";

const partials = new Partials({ card: "<b>{{ product.title }}</b>" });
const template = new Template("{% render 'card' for products as product %}", partials);

template.render({ products: [{ title: "Hat" }] }); // <b>Hat</b>
```

This works right away through WebAssembly. For the faster native addon, clone the repository, run `scripts/node.sh` in it, which needs Rust, and install the clone with `npm install ./blazing-liquid`. The package then loads the addon automatically. Values are read the way `JSON.stringify` reads them.

### Browsers

```html
<script type="module">
  import { Template } from "https://cdn.jsdelivr.net/gh/junyeongCHOI/blazing-liquid@v1.0.5/js/browser.js";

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

template.render({"products": [{"title": "Hat"}]})  # <b>Hat</b>
```

Needs Python 3.10 or later and Rust to build. Reads `dict`, `list`, `tuple`, `str`, `int`, `float`, `bool` and `None` directly. Other objects are rendered as the result of `__liquid__()`, or else `str()`.

### Go

```bash
go get github.com/junyeongCHOI/blazing-liquid/go@main
```

```go
import liquid "github.com/junyeongCHOI/blazing-liquid/go"

partials, err := liquid.NewPartials(map[string]string{"card": "<b>{{ product.title }}</b>"})
template, err := liquid.Parse("{% render 'card' for products as product %}", partials)
out, err := template.Render(map[string]any{
	"products": []map[string]string{{"title": "Hat"}},
}, nil)
```

Needs cgo. The library for macOS on Apple silicon is included. On other platforms, clone the repository and run `scripts/go.sh` first. Maps, slices and structs work as they are, and fields are named by their `liquid` or `json` tag.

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

### Variables of a template

`template.variables()`, in Go `template.Variables()`, lists the variables that a template may read from its data, for example to check the data before rendering.

```js
new Template("{% assign n = price | times: 2 %}{{ name }}: {{ n }}").variables(); // ["price", "name"]
```

Variables that the template always sets first are left out, and partials are not looked into. `self` in the list stands for any variable, as in `{{ self[name] }}`.

### Render options

| JavaScript | Python | Go | |
| --- | --- | --- | --- |
| `strict` | `strict` | `Strict` | Fail on the first render error instead of writing it to the output |
| `now` | `now` | `Now` | Time for `'now' \| date` |
| `utcOffset` | `utc_offset` | time zone of `Now` | Offset from UTC in seconds |
| `limits` | `limits` | `Limits` | Upper bounds for output length and work |

## Performance

| | Render | Parse | Binary |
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

Geometric mean of the ten benchmark templates in liquid-spec on an Apple M5. Render times include handing over the data, except for Rust, which starts from data already in the engine's format. Bun and Node.js use the native addon unless marked WebAssembly. LiquidJS writes slightly different output for six of the ten templates.

In Node.js, WebAssembly can be faster for templates that loop over large arrays: 257 µs against 358 µs for 1,000 objects. Import `blazing-liquid/wasm` to use it.

### Memory

| Node.js 22 | Addon | WebAssembly | LiquidJS 10.31 |
| --- | ---: | ---: | ---: |
| One parsed template | 16.2 KB | 19.1 KB | 62.5 KB |
| JavaScript heap allocated per render | 5.3 KB | 6.4 KB | 210 KB |
| Peak while sorting and listing 20,000 products | 26 MB | 41 MB | 130 MB |

The first two rows use the four benchmark templates without partials, 3.3 KB of source on average. The engine's own memory is outside the JavaScript heap and reused between renders, so the second row leaves it out. The last row is the growth of the whole process over 20 renders, without the product data.

## How it works

- **Small values.** Every value takes 16 bytes and is copied, never reference counted.
- **One arena per render.** Memory is handed out by moving a pointer and released all at once.
- **Names resolved early.** Variables become numbered slots during parsing. Each property access remembers where it found its key.
- **Data stays where it is.** The engine asks JavaScript, Python or Go only for what the template reads.

## FAQ

### Is it compatible with Shopify Liquid?

It implements the core language and passes all 6,551 liquid-spec tests that apply to it. Another 1,005 are skipped because they need Ruby objects, Shopify's own tags and filters, or non-UTF-8 strings. Templates are parsed in `strict2` mode, so some malformed templates that Ruby Liquid accepts are rejected. Unlike in Ruby Liquid, names may use letters of any script, as in `{{ 이름 }}`.

### Can it replace LiquidJS?

Yes, if you use standard tags and filters. The API is different, and custom tags and filters are not supported.

### Is it safe for templates written by users?

Templates cannot run code or read files. They can still use a lot of time and memory, so always set `limits`, including `filterScore` (`filter_score` in Python, `FilterScore` in Go): what filters read and return on the way counts only there.

### Does it handle time zones?

Only as a fixed offset from UTC. Daylight saving time is not calculated.

## Development

| | Build | Test |
| --- | --- | --- |
| Rust | `cargo build --release` | `cargo test` |
| JavaScript | `scripts/wasm.sh`, `scripts/node.sh` | `cd js && node --test` |
| Python | `scripts/python.sh` | `python3 python/test.py` |
| Go | `scripts/go.sh` | `cd go && go test .` |
| liquid-spec | `cargo build --release --example spec` | `liquid-spec run spec/adapter.rb` |

WebAssembly needs the `wasm32-unknown-unknown` target and `wasm-opt` from Binaryen. The JavaScript tests cover both WebAssembly and the addon, so build both first.

## License

[MIT](LICENSE)
