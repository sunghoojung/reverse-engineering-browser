// One of two modules that import each other.
import { second } from "./cycle-b.js";
export const name = "first";
export const count = { times: 0 };
export function other() { count.times += 1; return second + new URL(import.meta.url).pathname.length; }
export { waited } from "./cycle-late.js";
