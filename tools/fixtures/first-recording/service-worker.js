// Repository-owned test worker of tools/first-real-recording.py: it answers one
// address itself, from its cache the second time, and leaves the rest alone.
const kept = "first-recording";
self.addEventListener("install", (event) => event.waitUntil((async () => {
  await (await caches.open(kept)).put("greeting", new Response("hello"));
  await self.skipWaiting();
})()));
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (event) => {
  const address = new URL(event.request.url);
  if (!address.pathname.endsWith("/made-up.json")) return;
  event.respondWith((async () => {
    const cache = await caches.open(kept);
    const known = await cache.match(event.request);
    if (known) return known;
    let value = Number(address.searchParams.get("seed"));
    for (let i = 0; i < 5000; i += 1) value = (value * 31 + i) % 1000003;
    const made = new Response(JSON.stringify({ value }), { headers: { "X-From": "worker" } });
    event.waitUntil(cache.put(event.request, made.clone()));
    return made;
  })());
});
self.addEventListener("message", (event) => {
  event.waitUntil((async () => {
    const greeting = await (await caches.match("greeting")).text();
    const pages = await self.clients.matchAll();
    event.source.postMessage({ fixed: event.data.seed + greeting.length + pages.length,
                               mixed: Math.floor(performance.now()) % 1000 });
  })());
});
