// Browsers and bundlers that understand `new URL(..., import.meta.url)`.
import { create, LiquidError } from "./core.js";

const module = await WebAssembly.compileStreaming(fetch(new URL("./liquid.wasm", import.meta.url)));
export const { Template, Partials } = create(module);
export { LiquidError };
