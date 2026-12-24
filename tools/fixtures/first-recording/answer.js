// Repository-owned test page code of tools/first-real-recording.py. Every page
// sends one answer to the server that served it: `fixed` depends only on the
// seed in the address, so two runs of one seed must give the same value, and
// `mixed` also depends on the clock and on random numbers. The browser changes a
// little in each session what tells one machine from another: pixels, samples of a
// sound, sizes, plugins, numbers of the machine. Those go into `mixed`, and into
// `fixed` at most as a question that has one answer whatever the browser changed.
const params = new URLSearchParams(location.search);
const seed = Number(params.get("seed"));
const began = performance.now();
let answered = false;
function send(body) {
  if (answered) return;
  answered = true;
  fetch("/answer?run=" + encodeURIComponent(params.get("run")), {
    method: "POST",
    body: JSON.stringify({ ...body, ms: performance.now() - began }),
  });
}
function answer(fixed, mixed) {
  send({ fixed, mixed });
}
addEventListener("error", (event) => send({ error: String(event.message) }));
addEventListener("unhandledrejection", (event) => send({ error: String(event.reason) }));

// Arithmetic whose branches depend on the values, so a wrong input changes the
// path and not only the result.
function step(state, value) {
  return value & 1 ? (state * 31 + value) % 1000003 : (state ^ (value * 7)) % 1000003;
}
