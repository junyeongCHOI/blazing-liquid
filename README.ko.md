<p align="center"><img src="assets/banner.svg" alt="blazing-liquid" width="880"></p>

# blazing-liquid

blazing-liquid는 Rust로 만든 [Liquid](https://shopify.github.io/liquid/) 템플릿 엔진입니다. Node.js, Bun, 브라우저, Python, Go, Rust에서 쓸 수 있습니다. Node.js에서 LiquidJS보다 5.9배 빠르게 렌더하고, Shopify [liquid-spec](https://github.com/Shopify/liquid-spec)의 테스트 6,551개를 통과합니다. 런타임 의존성은 없습니다.

[English](README.md) | **한국어** | [简体中文](README.zh-CN.md) | [日本語](README.ja.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/benchmark-dark.svg">
  <img src="assets/benchmark-light.svg" alt="템플릿 렌더 시간. blazing-liquid: Rust 4.0 µs, Python 6.7 µs, Bun 9.3 µs, Go 10.2 µs, Node.js 11.6 µs. LiquidJS: Bun 50.8 µs, Node.js 68.6 µs." width="880">
</picture>

템플릿 하나를 렌더하는 시간입니다. 짧을수록 빠릅니다. [측정 방법](#성능)

## 사용법

아직 npm, PyPI, crates.io에 배포하지 않아서 아래 명령은 이 저장소에서 설치합니다. `Partials`와 `Template`은 한 번 만들어 재사용하세요.

### Node.js, Bun

```bash
npm install github:junyeongCHOI/blazing-liquid
```

```js
import { Partials, Template } from "blazing-liquid";

const partials = new Partials({ card: "<b>{{ product.title }}</b>" });
const template = new Template("{% render 'card' for products as product %}", partials);

template.render({ products: [{ title: "모자" }] }); // <b>모자</b>
```

설치하면 바로 WebAssembly로 동작합니다. 더 빠른 네이티브 애드온을 쓰려면 저장소를 복제해 `scripts/node.sh`를 실행하고(Rust 필요) `npm install ./blazing-liquid`로 설치하세요. 빌드한 애드온은 패키지가 알아서 불러옵니다. 값은 `JSON.stringify`와 같은 방식으로 읽습니다.

### 브라우저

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

template.render({"products": [{"title": "모자"}]})  # <b>모자</b>
```

Python 3.10 이상과 빌드용 Rust가 필요합니다. `dict`, `list`, `tuple`, `str`, `int`, `float`, `bool`, `None`을 직접 읽습니다. 다른 객체는 `__liquid__()`의 반환값으로 렌더하고, 이 메서드가 없으면 `str()`을 씁니다.

### Go

```bash
go get github.com/junyeongCHOI/blazing-liquid/go@main
```

```go
import liquid "github.com/junyeongCHOI/blazing-liquid/go"

partials, err := liquid.NewPartials(map[string]string{"card": "<b>{{ product.title }}</b>"})
template, err := liquid.Parse("{% render 'card' for products as product %}", partials)
out, err := template.Render(map[string]any{
	"products": []map[string]string{{"title": "모자"}},
}, nil)
```

cgo가 필요합니다. Apple Silicon macOS용 라이브러리는 들어 있습니다. 다른 플랫폼에서는 저장소를 복제해 `scripts/go.sh`를 먼저 실행하세요. 맵, 슬라이스, 구조체를 그대로 넘길 수 있고, 필드 이름은 `liquid`나 `json` 태그를 따릅니다.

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

### 템플릿의 변수 목록

`template.variables()`(Go는 `template.Variables()`)는 템플릿이 데이터에서 읽을 수 있는 변수의 이름을 돌려줍니다. 렌더링하기 전에 데이터를 확인할 때 쓸 수 있습니다.

```js
new Template("{% assign n = price | times: 2 %}{{ name }}: {{ n }}").variables(); // ["price", "name"]
```

템플릿이 항상 먼저 값을 정하는 변수는 빼고, 파셜 안은 살펴보지 않습니다. 목록의 `self`는 `{{ self[name] }}`처럼 어떤 변수든 읽을 수 있다는 뜻입니다.

### 렌더 옵션

| JavaScript | Python | Go | |
| --- | --- | --- | --- |
| `strict` | `strict` | `Strict` | 렌더 오류를 출력에 쓰지 않고 첫 오류에서 실패 |
| `now` | `now` | `Now` | `'now' \| date`에 쓸 시각 |
| `utcOffset` | `utc_offset` | `Now`의 시간대 | UTC와의 차이(초) |
| `limits` | `limits` | `Limits` | 출력 길이와 작업량의 상한 |

## 성능

| | 렌더 | 파싱 | 바이너리 |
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

liquid-spec의 벤치마크 템플릿 10개를 Apple M5에서 측정한 기하평균입니다. 렌더 시간에는 데이터를 넘기는 시간이 들어 있습니다. Rust만 엔진 형식으로 미리 변환한 데이터를 썼습니다. Bun과 Node.js는 WebAssembly 표시가 없으면 네이티브 애드온으로 측정했습니다. LiquidJS는 10개 중 6개에서 출력이 조금 다릅니다.

Node.js에서 큰 배열을 순회하는 템플릿은 WebAssembly가 더 빠를 수 있습니다. 객체 1,000개를 순회할 때 애드온은 358 µs, WebAssembly는 257 µs가 걸렸습니다. `blazing-liquid/wasm`을 불러오면 WebAssembly를 씁니다.

### 메모리

| Node.js 22 | 애드온 | WebAssembly | LiquidJS 10.31 |
| --- | ---: | ---: | ---: |
| 파싱한 템플릿 하나 | 16.2 KB | 19.1 KB | 62.5 KB |
| 렌더 한 번에 할당하는 JavaScript 힙 | 5.3 KB | 6.4 KB | 210 KB |
| 상품 20,000개를 정렬하고 출력할 때의 최대 사용량 | 26 MB | 41 MB | 130 MB |

위 두 항목은 벤치마크 템플릿 중 partial이 없는 4개로 측정했습니다. 원본 크기는 평균 3.3 KB입니다. 엔진이 쓰는 메모리는 JavaScript 힙 밖에 있고 다음 렌더에서 재사용하므로 두 번째 항목에 넣지 않았습니다. 마지막 항목은 20번 렌더하는 동안 프로세스 전체에서 늘어난 양이며, 상품 데이터는 뺐습니다.

## 동작 방식

- **작은 값:** 모든 값은 16바이트입니다. 참조 횟수를 세지 않고 그대로 복사합니다.
- **렌더마다 아레나 하나:** 포인터를 옮겨 메모리를 할당하고, 렌더가 끝나면 한꺼번에 해제합니다.
- **미리 정한 변수 위치:** 변수 이름은 파싱할 때 번호로 바꿉니다. 속성을 읽는 자리마다 키를 찾은 위치를 기억합니다.
- **필요한 데이터만 읽기:** 데이터는 JavaScript, Python, Go에 그대로 두고 템플릿이 읽는 부분만 가져옵니다.

## 자주 묻는 질문

### Shopify Liquid와 호환되나요?

핵심 문법을 모두 구현했고, 해당하는 liquid-spec 테스트 6,551개를 전부 통과합니다. Ruby 객체, Shopify 전용 태그와 필터, UTF-8이 아닌 문자열이 필요한 1,005개는 건너뜁니다. `strict2` 모드로 파싱하므로 Ruby Liquid가 허용하는 잘못된 템플릿 일부는 거부합니다. Ruby Liquid와 달리 `{{ 이름 }}`처럼 한글 등 모든 문자로 된 이름을 쓸 수 있습니다.

### LiquidJS를 대체할 수 있나요?

표준 태그와 필터만 쓴다면 가능합니다. API는 다르며, 사용자 정의 태그와 필터는 지원하지 않습니다.

### 사용자가 작성한 템플릿을 렌더해도 안전한가요?

템플릿은 코드를 실행하거나 파일을 읽을 수 없습니다. 다만 시간과 메모리를 많이 쓸 수는 있으니 `limits`를 꼭 지정하세요. 필터가 중간에 읽고 만드는 양은 `filterScore`(Python은 `filter_score`, Go는 `FilterScore`)로만 제한되므로 함께 지정해야 합니다.

### 시간대를 지원하나요?

고정된 UTC 오프셋만 지원합니다. 일광 절약 시간은 계산하지 않습니다.

## 개발

| | 빌드 | 테스트 |
| --- | --- | --- |
| Rust | `cargo build --release` | `cargo test` |
| JavaScript | `scripts/wasm.sh`, `scripts/node.sh` | `cd js && node --test` |
| Python | `scripts/python.sh` | `python3 python/test.py` |
| Go | `scripts/go.sh` | `cd go && go test .` |
| liquid-spec | `cargo build --release --example spec` | `liquid-spec run spec/adapter.rb` |

WebAssembly를 빌드하려면 `wasm32-unknown-unknown` 타깃과 Binaryen의 `wasm-opt`가 필요합니다. JavaScript 테스트는 WebAssembly와 애드온을 모두 검사하므로 둘 다 먼저 빌드하세요.

## 라이선스

[MIT](LICENSE)
