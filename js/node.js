// Node.js and Bun: the native addon where there is one, WebAssembly anywhere else.
import { native, wasm } from "./backends.js";
export { LiquidError } from "./core.js";

let api;
try {
  api = native();
} catch {
  api = wasm();
}
export const { Template, Partials } = api;
