// Repository-owned test page code of tools/first-real-recording.py.
// The worker of installed.html: it keeps files, answers for the network and tells its pages.
import { add } from "./module-b.js";
const NAME = "own-1", seed = Number(new URL(location).searchParams.get("seed")), room = new BroadcastChannel("own");
addEventListener("install", (event) => {
  event.waitUntil((async () => {
    const cache = await caches.open(NAME);
    await cache.addAll(["answer.js", new Request("data.json?seed=1", { cache: "reload" })]);
    await cache.put("kept.txt", new Response("kept " + seed, { headers: { "Content-Type": "text/plain" } }));
    await skipWaiting();
  })());
});
addEventListener("activate", (event) => event.waitUntil(Promise.all([caches.keys().then((all) => Promise.all(all.filter((one) => one !== NAME).map((one) => caches.delete(one)))), clients.claim(), registration.navigationPreload?.setHeaderValue("own")])));
const routes = {
  "kept.txt": (request) => caches.match(request),
  "made.json": async (request) => Response.json({ sum: (await request.text()).length + seed, method: request.method }),
  "data.json": async (request) => { const got = await fetch(request), copy = got.clone(); (await caches.open(NAME)).put(request, copy); const headers = new Headers(got.headers); headers.set("x-worker", typeof add); return new Response(got.body, { status: got.status, headers }); },
  streamed: () => { let left = 3; return new Response(new ReadableStream({ async pull(controller) { if (left-- > 0) controller.enqueue(new Uint8Array(4)); else controller.close(); } }).pipeThrough(new TransformStream({ transform(part, controller) { controller.enqueue(part); controller.enqueue(part.slice(1)); } }))); },
  refused: () => Response.error(),
};
addEventListener("fetch", (event) => {
  const name = new URL(event.request.url).pathname.split("/").pop(), route = routes[name];
  if (route) event.respondWith(route(event.request));
  else if (name === "moved") event.respondWith(fetch("moved.js"));
});
addEventListener("message", ({ data: { question, more }, ports: [port], source, waitUntil }) => {
  const answers = { caches: async () => (await caches.keys()).length, clients: async () => (await clients.matchAll({ type: "window" })).length, sum: () => ({ total: more.reduce((all, one) => all + one, 0) }), tell: async () => { room.postMessage("everyone"); const page = await clients.get(source.id); page.postMessage({ about: "one page" }); return page.url.length > 20; } };
  Promise.resolve(answers[question]()).then((answer) => port.postMessage(answer));
});
