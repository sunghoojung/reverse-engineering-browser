// Repository-owned test page code of tools/first-real-recording.py: a dialog
// that asks, remembers the answer in a cookie, and lets only the scripts run
// that were agreed to.
(async () => {
  let fixed = seed;
  const events = [], heard = (name) => { events.push(name); fixed = step(fixed, name.length); };
  const listeners = new Map(); let next = 1;
  const choice = new Proxy({ needed: true, statistics: false, marketing: false }, {
    set(target, name, value) {
      if (target[name] === value) return true;
      target[name] = value; heard("set " + String(name));
      dispatchEvent(new CustomEvent("consent-change", { detail: { name, value } }));
      return true;
    },
    deleteProperty() { return false; },
  });
  const status = (name) => ({ eventStatus: name, listenerId: 0, purpose: { consents: { ...choice } }, text: btoa(JSON.stringify(choice)) });
  const commands = {
    ping: (callback) => callback({ loaded: true, status: "loaded" }, true),
    addEventListener: (callback) => { const id = next++; listeners.set(id, callback); callback({ ...status("shown"), listenerId: id }, true); },
    removeEventListener: (callback, id) => callback(listeners.delete(id)),
    getData: (callback) => callback(status("asked"), true),
  };
  const waiting = window.__consent();
  window.__consent = (command, version, callback, parameter) => commands[command] ? commands[command](callback, parameter) : callback(null, false);
  for (const [command, version, callback, parameter] of waiting) window.__consent(command, version, callback, parameter);

  const sheet = document.createElement("style");
  sheet.textContent = `.ask{position:fixed;inset:auto 0 0;border:0;padding:12px;transition:opacity 20ms} .ask::backdrop{background:#0008}
    @media (max-width: 40em){.ask{padding:6px}} .ask[data-gone]{opacity:0}`;
  document.head.append(sheet);
  document.body.insertAdjacentHTML("beforeend", `<dialog class="ask" aria-labelledby="ask-title"><form method="dialog">
    <h2 id="ask-title">May we count visits?</h2>
    ${["needed", "statistics", "marketing"].map((name) => `<label><input type="checkbox" name="${name}" ${name === "needed" ? "checked disabled" : ""}>${name}</label>`).join("")}
    <button value="some">Save</button> <button value="all">Allow all</button></form></dialog>`);
  const dialog = document.querySelector("dialog.ask"), form = dialog.querySelector("form");
  fixed = step(fixed, sheet.sheet.cssRules.length + sheet.sheet.cssRules[2].conditionText.length);
  fixed = step(fixed, getComputedStyle(dialog).getPropertyValue("position").length);

  // What the dialog changes, others watch.
  let changes = 0;
  const watcher = new MutationObserver((records) => { for (const { type } of records) changes += type === "attributes" ? 1 : 10; });
  watcher.observe(dialog, { attributes: true, attributeOldValue: true });
  const narrow = matchMedia("(max-width: 1px)");
  narrow.addEventListener("change", () => heard("never")); fixed = step(fixed, narrow.matches ? 1 : 2);
  addEventListener("consent-change", ({ detail }) => { for (const [id, callback] of listeners) callback({ ...status("changed " + detail.name), listenerId: id }, true); });
  window.__consent("addEventListener", 2, (value) => { fixed = step(fixed, value.eventStatus.length + value.text.length); });

  // The dialog keeps the keyboard inside.
  dialog.addEventListener("keydown", (event) => {
    if (event.key !== "Tab") return;
    const stops = [...dialog.querySelectorAll("button, input:not([disabled])")], at = stops.indexOf(document.activeElement);
    stops[(at + (event.shiftKey ? -1 : 1) + stops.length) % stops.length].focus(); event.preventDefault();
  });
  dialog.showModal();
  heard(document.activeElement.name || document.activeElement.value || "nothing");
  for (let i = 0; i < 2; i += 1) document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
  heard(document.activeElement.value);
  form.elements.statistics.click();
  const closed = new Promise((resolve) => dialog.addEventListener("close", resolve, { once: true }));
  form.addEventListener("submit", (event) => {
    heard(event.submitter.value);
    const given = new FormData(form, event.submitter);
    for (const name of ["statistics", "marketing"]) choice[name] = given.has(name);
  });
  form.requestSubmit(form.querySelector("button[value=some]"));
  await closed;
  heard(dialog.returnValue);
  const fading = dialog.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 20, fill: "forwards" });
  await fading.finished; dialog.setAttribute("data-gone", ""); await Promise.resolve();
  fixed = step(fixed, changes + fading.playState.length); watcher.disconnect(); dialog.remove();

  document.cookie = "own_consent=" + encodeURIComponent(JSON.stringify(choice)) + "; path=/; max-age=60; samesite=strict";
  const stored = JSON.parse(decodeURIComponent(document.cookie.match(/(?:^|; )own_consent=([^;]*)/)[1]));
  fixed = step(fixed, Object.keys(stored).length + (stored.statistics ? 1 : 2));
  // Only now do the scripts run that were agreed to.
  for (const held of document.querySelectorAll('script[type="text/plain"][data-category]')) {
    if (!stored[held.dataset.category]) continue;
    const live = document.createElement("script");
    for (const { name, value } of held.attributes) if (name !== "type") live.setAttribute(name, value);
    live.text = held.text; held.replaceWith(live);
  }
  fixed = step(fixed, window.unlocked);
  // A frame asks as advertisers' frames do.
  const back = new Promise((resolve) => addEventListener("message", (event) => { if (event.data.told) resolve(event.data.told); }));
  const frame = document.createElement("iframe");
  frame.srcdoc = `<script>addEventListener("message", ({ data }) => { if (data.__consentReturn) parent.postMessage({ told: data.__consentReturn }, "*"); });
    let host = window; while (!host.frames.__ownLocator) host = host.parent;
    host.postMessage(JSON.stringify({ __consentCall: { command: "getData", version: 2, callId: "c1" } }), "*");<\/script>`;
  document.body.append(frame);
  const told = await back;
  fixed = step(fixed, told.callId.length + (told.value.purpose.consents.statistics ? 5 : 6) + events.length);
  answer(fixed, step(fixed, Math.floor(performance.now())));
})().catch((error) => send({ error: String(error && error.stack) }));
