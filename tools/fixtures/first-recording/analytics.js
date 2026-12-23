// Repository-owned test page code of tools/first-real-recording.py: what a tag
// that measures visits reads, wraps and sends. It sends to its own server only.
(async () => {
  let fixed = seed, mixed = seed;
  const own = new URL(document.currentScript ? document.currentScript.src : document.querySelector('script[src*="analytics.js"]').src);
  fixed = step(fixed, own.searchParams.get("id").length);
  // The queue the page filled before this script came.
  const layer = window[own.searchParams.get("l")], commands = [];
  const take = (entry) => { commands.push(entry[0]); fixed = step(fixed, entry.length + String(entry[0]).length); };
  for (const entry of layer) take(entry);
  const push = layer.push; layer.push = function (...entries) { const n = push.apply(this, entries); entries.forEach(take); return n; };
  // Who is this? A name of its own in a cookie and in storage.
  const cookie = (name) => document.cookie.split("; ").find((part) => part.startsWith(name + "="))?.split("=")[1];
  let visitor = cookie("_own") || localStorage.getItem("_own");
  if (!visitor) {
    visitor = "OWN1." + Math.floor(Math.random() * 2147483647) + "." + Math.floor(Date.now() / 1000);
    document.cookie = "_own=" + visitor + "; path=/; max-age=60; samesite=lax";
    try { localStorage.setItem("_own", visitor); } catch { mixed = step(mixed, 1); }
  }
  mixed = step(mixed, visitor.length + (cookie("_own") === visitor ? 1 : 2));
  fixed = step(fixed, visitor.split(".").length);
  const { width, height, colorDepth, availWidth } = screen;
  const facts = {
    dl: location.href, dr: document.referrer, dt: document.title, de: document.characterSet, sr: width + "x" + height,
    sd: colorDepth, aw: availWidth, vp: innerWidth + "x" + innerHeight, dpr: devicePixelRatio, ul: navigator.language,
    uls: navigator.languages.join(), tz: Intl.DateTimeFormat().resolvedOptions().timeZone, off: new Date().getTimezoneOffset(),
    cid: visitor, ck: navigator.cookieEnabled, on: navigator.onLine, dnt: navigator.doNotTrack, ref: history.length,
    touch: navigator.maxTouchPoints, mem: navigator.deviceMemory, net: navigator.connection && navigator.connection.effectiveType,
    vis: document.visibilityState, focus: document.hasFocus(), scheme: matchMedia("(prefers-color-scheme: dark)").matches,
  };
  for (const [name, value] of Object.entries(facts)) mixed = step(mixed, name.length + String(value).length);
  const brands = navigator.userAgentData;
  if (brands) {
    const more = await brands.getHighEntropyValues(["architecture", "platformVersion", "fullVersionList"]);
    mixed = step(mixed, JSON.stringify(more).length + brands.brands.length + (brands.mobile ? 1 : 0));
  }
  // The page's own calls pass through here from now on.
  const { fetch: plainFetch, history: past } = window, { pushState } = past, { open, send: sendRequest } = XMLHttpRequest.prototype;
  const seen = [];
  window.fetch = function (input, init) {
    const from = performance.now(), address = input instanceof Request ? input.url : String(input);
    return plainFetch.apply(this, arguments).then((response) => { seen.push([address.length, response.status, performance.now() - from]); return response; });
  };
  past.pushState = function (state, title, address) { pushState.apply(this, arguments); layer.push({ 0: "page", length: 1, address }); };
  XMLHttpRequest.prototype.open = function (method, address) { this.told = { method, address }; return open.apply(this, arguments); };
  XMLHttpRequest.prototype.send = function (body) {
    this.addEventListener("loadend", () => seen.push([this.told.method.length, this.status, this.getAllResponseHeaders().split("\r\n").length > 1]));
    return sendRequest.apply(this, arguments);
  };
  addEventListener("popstate", (event) => { fixed = step(fixed, event.state === null ? 1 : event.state.n + 2); });
  document.addEventListener("click", (event) => {
    const link = event.target.closest && event.target.closest("a[href]");
    if (link && link.hostname !== location.hostname) { event.preventDefault(); layer.push({ 0: "outbound", length: 1, host: link.hostname }); }
  }, true);
  document.getElementById("out").click();
  history.pushState({ n: 1 }, "", "#one"); history.pushState({ n: 2 }, "", "#two");
  await new Promise((resolve) => { addEventListener("popstate", resolve, { once: true }); history.back(); });
  await (await fetch(new Request("data.json?seed=" + seed))).text();
  await new Promise((resolve) => {
    const request = new XMLHttpRequest();
    request.responseType = "json";
    request.onload = () => { for (const value of request.response.values) fixed = step(fixed, value); };
    request.onloadend = () => setTimeout(resolve, 0);
    request.open("GET", "data.json?seed=" + seed, true); request.setRequestHeader("X-Own", "1"); request.send();
  });
  fixed = step(fixed, seen.length + seen[1][0]);
  // How fast was it?
  const metrics = {};
  const watch = (type, note) => {
    if (!PerformanceObserver.supportedEntryTypes.includes(type)) return;
    new PerformanceObserver((list) => list.getEntries().forEach(note)).observe({ type, buffered: true });
  };
  watch("largest-contentful-paint", (entry) => { metrics.lcp = entry.startTime; metrics.what = entry.element && entry.element.tagName; });
  watch("layout-shift", (entry) => { if (!entry.hadRecentInput) metrics.cls = (metrics.cls || 0) + entry.value; });
  watch("paint", (entry) => { metrics[entry.name] = entry.startTime; });
  watch("longtask", (entry) => { metrics.long = (metrics.long || 0) + entry.duration; });
  const [visit] = performance.getEntriesByType("navigation");
  metrics.ttfb = visit.responseStart; metrics.dom = visit.domContentLoadedEventEnd; metrics.proto = visit.nextHopProtocol;
  for (const { name, initiatorType, transferSize } of performance.getEntriesByType("resource")) mixed = step(mixed, name.length + initiatorType.length + transferSize);
  mixed = step(mixed, Object.keys(visit.toJSON()).length + Object.keys(performance.timing.toJSON()).length);
  await new Promise((resolve) => setTimeout(resolve, 120));
  for (const [name, value] of Object.entries(metrics)) mixed = step(mixed, name.length + String(value).length);
  const body = new Blob([JSON.stringify({ facts, metrics, commands })], { type: "text/plain" });
  mixed = step(mixed, body.size);
  fixed = step(fixed, navigator.sendBeacon("missing-collect", body) ? 1 : 2);
  new Image().src = "missing-pixel.gif?" + new URLSearchParams({ v: 1, cid: visitor });
  fetch("missing-collect", { method: "POST", body, keepalive: true, mode: "no-cors", credentials: "include" }).catch(() => {});
  fixed = step(fixed, commands.length);
  answer(fixed, mixed);
})().catch((error) => send({ error: String(error && error.stack) }));
