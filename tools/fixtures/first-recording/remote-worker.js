// Repository-owned test page code of tools/first-real-recording.py: the other side of remote.html.
import { serve } from "./remote.js";
class Counter { #value; constructor(value) { this.#value = value; } get value() { return this.#value; } set value(next) { this.#value = next; } more() { this.#value += 1; return this.#value; } }
serve({
  version: 3, Counter,
  add: (a, b) => a + b,
  nested: { list: [1, 2, 3, 4], sum: (values) => values.reduce((all, one) => all + one, 0) },
  fails(text) { throw new RangeError("no " + text); },
  async each(values, call) { let sum = 0; for (const value of values) sum += await call(value); return sum; },
  total: (bytes) => bytes.reduce((all, one) => all + one, 0),
  table: (size) => new Map([...Array.from({ length: size }, (_, i) => [i, "x".repeat(i)]), ["when", new Date(5)]]),
}, self);
