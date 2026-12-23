import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test as add } from "node:test";
import { native, wasm } from "./backends.js";
import { LiquidError } from "./node.js";

add("both package.json files describe the same package", () => {
  const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url)));
  const inner = read("./package.json");
  const at = (v) => (typeof v === "string" ? v.replace("./", "./js/") : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, at(x)])));
  const { version, exports, types } = read("../package.json");
  assert.deepEqual({ version, exports, types }, { version: inner.version, exports: at(inner.exports), types: at(inner.types) });
});

for (const backend of [native, wasm]) {
  const { Partials, Template } = backend();
  const test = (name, f) => add(`${backend.name}: ${name}`, f);
  const render = (source, data, options) => new Template(source).render(data, options);

  for (const c of JSON.parse(readFileSync(new URL("../tests/cases.json", import.meta.url)))) {
    test(c.name, () => {
      const t = new Template(c.template, new Partials(c.partials));
      // Twice, because the first render leaves lookup hints behind.
      for (let i = 0; i < 2; i++) assert.equal(t.render(c.data, { now: 1704067318000 }), c.output);
    });
  }

  test("variables", () => {
    for (const [source, names] of JSON.parse(readFileSync(new URL("../tests/variables.json", import.meta.url))))
      assert.deepEqual(new Template(source).variables(), names, source);
    const name = "가".repeat(100000);
    assert.deepEqual(new Template(`{{ ${name} }}`).variables(), [name]);
  });

  test("JavaScript values", () => {
    const data = {
      big: 2n ** 80n, small: -(2n ** 63n), int64: 2n ** 62n + 1n, float: 1e300, nan: NaN, zero: -0,
      date: new Date(0), json: { toJSON: () => ["x"] }, f() {}, undef: undefined, alone: "\ud800!",
      long: "가".repeat(5000),
    };
    assert.equal(render("{{ big }} {{ small }} {{ int64 }} {{ zero }} {{ nan }}|{{ f }}|{{ undef }}|", data),
      "1208925819614629174706176 -9223372036854775808 4611686018427387905 0 |||");
    assert.equal(render("{{ date }} {{ json[0] }} {{ alone }} {{ long.size }}", data), "1970-01-01T00:00:00.000Z x \ufffd! 5000");
    assert.equal(render("{{ o }}", { o: { a: undefined, b: () => 1, c: 1 } }), '{"c"=>1}');
    assert.equal(render("{{ long }}{{ long }}", data), data.long.repeat(2));
  });

  test("only reads what the template uses", () => {
    const seen = [];
    const data = new Proxy({ a: 1, b: 2 }, { get: (o, k) => (seen.push(k), o[k]) });
    render("{{ a }}{{ a }}", data);
    assert.deepEqual(seen, ["a"]);
  });

  test("instances with inherited getters", () => {
    class Product {
      #price = 5;
      get price() { return this.#price; }
    }
    assert.equal(render("{{ p.price }}{{ p.__proto__ }}", { p: new Product() }), "5");
  });

  test("errors", () => {
    assert.throws(() => new Template("{% if %}"), LiquidError);
    assert.throws(() => new Partials({ a: "{{" }), /\(a line 1\)/);
    assert.throws(() => render("{{ 1 | divided_by: 0 }}", {}, { strict: true }), /divided by 0/);
    assert.throws(() => render("{{ x }}", { get x() { throw new RangeError("mine"); } }), RangeError);
    const loop = {};
    loop.self = [loop, loop, loop];
    assert.throws(() => render("{{ loop }}", { loop }), /cycle/);
    assert.equal(render("{{ loop.self[1].self[2].self.size }}", { loop }), "3");
    assert.equal(render("ok"), "ok");
  });

  test("limits", () => {
    const source = "{% for i in (1..100) %}xxxxxxxxxx{% endfor %}";
    assert.match(render(source, {}, { limits: { renderLength: 100 } }), /Memory limits exceeded/);
    assert.equal(render(source, {}, { limits: { renderLength: 1000 } }).length, 1000);
  });

  test("limits are checked", () => {
    const text = (limits) => render("{{ s }}", { s: "x".repeat(1000) }, { limits });
    assert.match(text({ renderLength: "100" }), /Memory limits exceeded/);
    for (const l of [Infinity, 2 ** 70, null, undefined, 1000.5]) assert.equal(text({ renderLength: l }).length, 1000);
    for (const l of [NaN, "", "1k", -1, {}]) assert.throws(() => text({ renderLength: l }), TypeError);
  });

  test("filters work within their limit", () => {
    const text = (source, filterScore) => render(source, { a: ["b", "a"] }, { limits: { filterScore } });
    assert.equal(text("{{ (1..1000) | reverse | first }}", 10_000), "1000");
    assert.match(text("{{ (1..1000) | reverse | first }}", 1000), /Memory limits exceeded/);
    assert.equal(text("{{ a | sort | join }}", 100), "a b");
    assert.match(text("{{ a | sort | join }}", 8), /Memory limits exceeded/);
    // Nested arrays count as they are loaded.
    const b = Array(100).fill("x");
    const nested = (filterScore) => render("{{ a | has: 'y' }}", { a: [b, b] }, { limits: { filterScore } });
    assert.equal(nested(10_000), "false");
    assert.match(nested(150), /Memory limits exceeded/);
  });

  test("limits do not load what is only assigned", () => {
    const a = { name: "n", get other() { throw new Error("read"); } };
    a.self = a;
    const limits = { assignScore: 100, cumulativeAssignScore: 100 };
    assert.equal(render("{% assign p = a %}{{ p.name }}", { a }, { limits }), "n");
  });

  test("hostile templates", () => {
    for (let i = 0; i < 2000; i++) render("{{ a['][-]'] }}");
    assert.throws(() => new Template("{% " + "liquid ".repeat(200000) + "%}"), /too deep/);
    assert.throws(() => new Template("{{ a[']" + "[".repeat(200000) + "'] }}"), /too deep/);
    assert.equal(render("hi {{ x }}", { x: 1 }), "hi 1");
  });

  test("more property names than are remembered", () => {
    const t = new Template("{{ a | map: k }}{{ a[0][k] }}");
    for (let i = 0; i < 1000; i++) assert.equal(t.render({ a: [{ ["k" + i]: i }], k: "k" + i }), `${i}${i}`);
    const long = "n".repeat(300);
    assert.equal(render(`{{ o.${long} }}{{ o.${long} }}`, { o: { [long]: 1 } }), "11");
    const names = Array.from({ length: 70000 }, (_, i) => "p" + i);
    const o = Object.fromEntries(names.map((k, i) => [k, i % 10]));
    assert.equal(render(names.map((k) => `{{ o.${k} }}`).join(""), { o }), names.map((_, i) => i % 10).join(""));
  });

  test("containers that change while they are converted", () => {
    const list = [{ toJSON: () => (list.push(...Array(3000).fill("x".repeat(50))), 1) }, 2];
    assert.ok(render("{{ l }}", { l: list }).startsWith("12"));
    const shrinking = [{ toJSON: () => ((shrinking.length = 1), 1) }, 2, 3];
    assert.equal(render("{{ l }}", { l: shrinking }), "1");
  });

  test("outputs longer than a string can be", () => {
    // Bun's strings may be longer, and other engines differ in the error.
    if (globalThis.Bun) return;
    const t = new Template("{% for i in (1..54000) %}{{ s }}{% endfor %}");
    assert.throws(() => t.render({ s: "x".repeat(10000) }));
    assert.equal(render("hi {{ x }}", { x: 1 }), "hi 1");
  });

  test("nested renders and large outputs", () => {
    const inner = new Template("{{ v }}");
    assert.equal(render("{{ a }}{{ b.c }}{{ a }}", { a: "a", b: { get c() { return inner.render({ v: "x".repeat(1e6) }); } } }).length, 1e6 + 2);
  });

  test("deep nesting", () => {
    const p = new Partials({ p: "{% if true %}".repeat(99) + "{% render 'p' %}" + "{% endif %}".repeat(99) });
    assert.match(new Template("{% render 'p' %}", p).render(), /too deep/);
  });

  test("memory stays bounded", () => {
    const t = new Template("{% for x in l %}{{ x.n | append: s }}{% endfor %}");
    const data = { s: "y".repeat(1000), l: Array.from({ length: 1000 }, (_, n) => ({ n })) };
    for (let i = 0; i < 300; i++) t.render(data);
    for (let i = 0; i < 5000; i++) new Template("{{ a | plus: 1 }}");
    globalThis.Bun?.gc(true); // detached views count until collected
    assert.ok(process.memoryUsage().arrayBuffers < 64 << 20);
  });
}
