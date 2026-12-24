import { count } from "./cycle-a.js";
globalThis.order?.push("ordered", count.times);
