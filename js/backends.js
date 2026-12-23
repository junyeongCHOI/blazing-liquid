// The two builds of the engine for Node.js and Bun. Both load synchronously, so `require` works.
import { Buffer } from "node:buffer";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { bounds, create, LiquidError } from "./core.js";

/** The addon for this platform; throws if there is none. */
export function native() {
  const engine = {};
  createRequire(import.meta.url)(`./native/${process.platform}-${process.arch}.node`).init(engine, LiquidError);

  class Partials {
    #handle;
    constructor(sources = {}) {
      this.#handle = engine.partials(Object.entries(sources).flat());
    }
    static handle(p) {
      return p?.#handle;
    }
  }
  class Template {
    #handle;
    #partials;
    constructor(source, partials) {
      this.#handle = engine.parse(source);
      this.#partials = Partials.handle(partials);
    }
    variables() {
      return engine.variables(this.#handle);
    }
    render(data, { strict = false, now = Date.now(), utcOffset = 0, limits } = {}) {
      const all = limits && bounds(limits);
      return engine.render(this.#handle, this.#partials, Object(data ?? {}), strict, now / 1000, utcOffset, all);
    }
  }
  return { Template, Partials };
}

export function wasm() {
  const view = (memory) => {
    const bytes = Buffer.from(memory);
    return { write: (text, at) => bytes.utf8Write(text, at), read: (from, to) => bytes.utf8Slice(from, to) };
  };
  return create(new WebAssembly.Module(readFileSync(new URL("./liquid.wasm", import.meta.url))), view);
}
