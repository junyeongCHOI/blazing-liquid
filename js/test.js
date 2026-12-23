import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test as add } from "node:test";
import { native, wasm } from "./backends.js";
import { LiquidError } from "./node.js";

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
