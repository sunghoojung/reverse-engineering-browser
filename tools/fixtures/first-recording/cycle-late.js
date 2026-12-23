// Waits at its top, for a file and for a task.
const answer = await fetch(new URL("data.json?seed=5", import.meta.url));
export let value = (await answer.json()).values.length;
export const waited = await new Promise((go) => setTimeout(go, 1, "waited"));
value += waited.length;
export default class Late { static made = waited; }
