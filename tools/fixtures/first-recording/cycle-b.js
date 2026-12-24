import { count, other } from "./cycle-a.js";
export let second = "unset";
let early = "no";
try { count.times += 1; } catch (error) { early = error.name; }
second = "second " + early + typeof other;
