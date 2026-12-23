// Node.js and Bun: always WebAssembly.
import { wasm } from "./backends.js";
export { LiquidError } from "./core.js";
export const { Template, Partials } = wasm();
