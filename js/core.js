// Data stays in JavaScript. While rendering, WebAssembly asks for the properties a template reads
// and gets them as 16-byte values written directly into its memory (see `Value` in value.rs).
const [NIL, BOOL, INT, FLOAT, STRING, ARRAY, OBJECT, BIG, HOST] = [1, 2, 3, 4, 5, 6, 7, 8, 14];
const LIMITS = [
  "renderLength",
  "renderScore",
  "assignScore",
  "cumulativeRenderScore",
  "cumulativeAssignScore",
  "filterScore",
];

/** Names are kept forever, so there is a limit for their number and length. */
const MAX_NAMES = 1 << 16;
const MAX_NAME = 256;
/** Levels of containers that may be converted at once, as `{{ object }}` does. */
const MAX_DEPTH = 100;

export class LiquidError extends Error {
  name = "LiquidError";
}

/** The limits in the order of `LIMITS`, with `Infinity` for those that are not set. */
export const bounds = (limits) =>
  LIMITS.map((key) => {
    const v = limits[key] ?? Infinity;
    const n = typeof v === "string" && !v.trim() ? NaN : Number(v);
    if (!(n >= 0)) throw new TypeError(`limits.${key} must be a positive number, not ${JSON.stringify(v)}`);
    return n;
  });

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
/** Text access to a memory buffer; platforms may bring something faster. */
const portable = (buffer) => {
  const bytes = new Uint8Array(buffer);
  return {
    write: (text, at) => encoder.encodeInto(text, bytes.subarray(at, at + text.length * 3)).written,
    read: (from, to) => decoder.decode(bytes.subarray(from, to)),
  };
};

/** Builds the API around a compiled module. */
export function create(module, view = portable) {
  // Views of the memory; growing it detaches them.
  let bytes = new Uint8Array(0);
  let words, floats, text;
  const refresh = () => {
    if (bytes.length > 0) return;
    const { buffer } = wasm.memory;
    bytes = new Uint8Array(buffer);
    words = new Int32Array(buffer);
    floats = new Float64Array(buffer);
    text = view(buffer);
  };

  // Property names in templates are decoded once; a site remembers its key as ~index.
  const keys = [];
  const keyIndex = new Map();

  // State of the running render. `context` is a `Ctx`: output pointer and length, then the arena's
  // current position and end.
  let context, objects, depths, level, failure;
  const idle = [];

  /** Reserves `size` bytes in the arena without using them up. */
  const reserve = (size, align) => {
    const at = (words[(context >> 2) + 2] + align - 1) & -align;
    if (at + size <= words[(context >> 2) + 3] && at > 0) return at;
    const fresh = wasm.bl_reserve(context, size);
    refresh();
    return fresh;
  };
  const writeString = (s, out) => {
    const { length } = s;
    const at = reserve(length * 3, 1);
    let n = 0;
    if (length < 48) for (let c; n < length && (c = s.charCodeAt(n)) < 128; n++) bytes[at + n] = c;
    if (n < length) n = text.write(s, at);
    words[(context >> 2) + 2] = at + n;
    words[out >> 2] = STRING;
    words[(out >> 2) + 1] = n;
    words[(out >> 2) + 2] = at;
  };
  /** Follows `JSON.stringify`, except that inherited properties are visible too. */
  const writeValue = (v, out) => {
    const at = out >> 2;
    switch (typeof v) {
      case "string":
        return writeString(v, out);
      case "number":
        if (Number.isInteger(v) && Math.abs(v) < 2 ** 63) {
          words[at] = INT;
          words[at + 2] = v | 0;
          words[at + 3] = v === (v | 0) ? v >> 31 : Math.floor(v / 2 ** 32);
        } else {
          words[at] = Number.isFinite(v) ? FLOAT : NIL;
          floats[(out >> 3) + 1] = v;
        }
        return;
      case "boolean":
        words[at] = BOOL | (v << 8);
        return;
      case "bigint":
        if (BigInt.asIntN(64, v) !== v) {
          writeString(String(v), out);
          words[at] = BIG;
          return;
        }
        words[at] = INT;
        words[at + 2] = Number(BigInt.asIntN(32, v));
        words[at + 3] = Number(BigInt.asIntN(32, v >> 32n));
        return;
      case "object": {
        if (v === null) break;
        const array = Array.isArray(v);
        if (!array && typeof v.toJSON === "function") return writeValue(v.toJSON(), out);
        if (level > MAX_DEPTH) throw new LiquidError("Liquid error: data is nested too deeply or contains a cycle");
        depths.push(level);
        words[at] = HOST | (array << 8);
        words[at + 1] = objects.push(v) - 1;
        words[at + 2] = words[context >> 2];
        return;
      }
    }
    words[at] = NIL;
  };
  // An exception must not unwind through WebAssembly frames, so it is kept for after the render.
  const env = {
    host_get(id, ptr, length, hint, out) {
      if (failure) return;
      try {
        refresh();
        level = 0;
        let key = hint && words[hint >> 2];
        if (key < 0) key = keys[~key];
        else {
          key = text.read(ptr, ptr + length);
          if (hint) {
            let index = keyIndex.get(key);
            if (index === undefined && keys.length < MAX_NAMES && length <= MAX_NAME)
              keyIndex.set(key, (index = keys.push(key) - 1));
            if (index !== undefined) words[hint >> 2] = ~index;
          }
        }
        const object = objects[id];
        if (Array.isArray(object) || key === "__proto__") return;
        const v = object[key];
        if (v !== undefined && typeof v !== "function") writeValue(v, out);
      } catch (e) {
        failure = { e };
      }
    },
    host_at(id, index, out) {
      if (failure) return;
      try {
        refresh();
        level = 0;
        const object = objects[id];
        if (Array.isArray(object)) writeValue(object.at(index), out);
      } catch (e) {
        failure = { e };
      }
    },
    host_load(id, out) {
      if (failure) return;
      try {
        refresh();
        level = depths[id] + 1;
        const object = objects[id];
        const array = Array.isArray(object);
        const list = array ? object : Object.keys(object);
        // `toJSON` may add items, for which there is no room.
        const { length } = list;
        let at = reserve(length * (array ? 16 : 32), 8);
        const from = at;
        words[(context >> 2) + 2] = from + length * (array ? 16 : 32);
        for (let i = 0; i < length; i++) {
          const item = list[i];
          let v = item;
          if (!array) {
            v = object[item];
            if (v === undefined || typeof v === "function") continue;
            writeString(item, at);
            at += 16;
          }
          writeValue(v, at);
          at += 16;
        }
        words[out >> 2] = array ? ARRAY : OBJECT;
        words[(out >> 2) + 1] = (at - from) / (array ? 16 : 32);
        words[(out >> 2) + 2] = from;
      } catch (e) {
        failure = { e };
      }
    },
  };
  const wasm = new WebAssembly.Instance(module, { env }).exports;

  /** Runs `f` with a context of its own, so that getters may render templates themselves. */
  const enter = (f) => {
    const outer = [context, objects, depths, level, failure];
    context = idle.pop() ?? wasm.bl_new();
    refresh();
    const stack = wasm.__stack_pointer.value;
    let trapped = false;
    try {
      return f();
    } catch (e) {
      trapped = e instanceof WebAssembly.RuntimeError || wasm.__stack_pointer.value !== stack;
      throw e;
    } finally {
      // A trap leaves WebAssembly's stack as it is, and the context in the middle of something.
      if (trapped) wasm.__stack_pointer.value = stack;
      else {
        wasm.bl_reset(context);
        idle.push(context);
      }
      [context, objects, depths, level, failure] = outer;
    }
  };
  /** Copies text in and passes its address and length on. */
  const pass = (s, f) => {
    const at = reserve(s.length * 3, 1);
    const n = text.write(s, at);
    words[(context >> 2) + 2] = at + n;
    return f(at, n);
  };
  const result = () => {
    refresh();
    const from = words[context >> 2];
    return text.read(from, from + words[(context >> 2) + 1]);
  };
  const free = new FinalizationRegistry(([drop, handle]) => wasm[drop](handle));

  class Partials {
    #handle = wasm.bl_partials_new();
    // Immutable afterwards: a getter could otherwise replace a partial that is being rendered.
    constructor(sources = {}) {
      free.register(this, ["bl_partials_drop", this.#handle]);
      for (const name in sources) {
        enter(() => {
          const add = (...at) =>
            pass(sources[name], (...from) => wasm.bl_partials_add(context, this.#handle, ...at, ...from));
          if (pass(name, add)) throw new LiquidError(result());
        });
      }
    }
    static handle(p) {
      return p ? p.#handle : 0;
    }
  }

  class Template {
    #handle;
    #partials;
    constructor(source, partials) {
      this.#partials = partials;
      enter(() => {
        this.#handle = pass(source, (...at) => wasm.bl_parse(context, ...at));
        if (!this.#handle) throw new LiquidError(result());
      });
      free.register(this, ["bl_template_drop", this.#handle]);
    }
    variables() {
      return enter(() => {
        wasm.bl_variables(context, this.#handle);
        refresh();
        const names = [];
        const view = new DataView(bytes.buffer);
        let at = words[context >> 2];
        const end = at + words[(context >> 2) + 1];
        while (at < end) {
          const from = at + 4;
          at = from + view.getUint32(at, true);
          names.push(text.read(from, at));
        }
        return names;
      });
    }
    render(data = {}, { strict = false, now = Date.now(), utcOffset = 0, limits } = {}) {
      return enter(() => {
        objects = [Object(data ?? {})];
        depths = [0];
        failure = undefined;
        let at = 0;
        if (limits) {
          const all = bounds(limits);
          const size = 8 * all.length;
          at = reserve(size, 8);
          words[(context >> 2) + 2] = at + size;
          const view = new BigUint64Array(wasm.memory.buffer, at, all.length);
          all.forEach((n, i) => (view[i] = n < 2 ** 64 ? BigInt(Math.floor(n)) : 2n ** 64n - 1n));
        }
        const partials = Partials.handle(this.#partials);
        const failed = wasm.bl_render(context, this.#handle, partials, strict, now / 1000, utcOffset, at);
        if (failure) throw failure.e;
        if (failed) throw new LiquidError(result());
        return result();
      });
    }
  }
  return { Template, Partials };
}
