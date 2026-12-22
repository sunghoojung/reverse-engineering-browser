// Repository-owned test page code of tools/first-real-recording.py.
import { add } from "./module-b.js";
export function mix(value) {
  for (let i = 0; i < 50; i += 1) value = add(value, i);
  return value;
}
