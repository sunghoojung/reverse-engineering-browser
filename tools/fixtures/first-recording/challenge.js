// Repository-owned test page code of tools/first-real-recording.py. A challenge
// of our own, in the shape such scripts have: hidden texts, a list of looks at
// the browser that each may fail, work for a thread of its own, and one sealed
// answer. It asks nobody but the server it came from.
(async () => {
  const hidden = ["Y2BsdWV2", "am1oeX5+aGo=", "fWZ3f3NnYWdz"], turned = new Map();
  const text = (at) => {
    if (!turned.has(at)) turned.set(at, Array.from(atob(hidden[at]), (c, i) => String.fromCharCode(c.charCodeAt(0) ^ (at * 7 + i))).join(""));
    return turned.get(at);
  };
  const mix = (state, value) => { state = Math.imul(state ^ value, 0x5bd1e995); return (state ^ (state >>> 15)) >>> 0; };
  const hash = (value) => { let state = 0x9747b28c; const words = typeof value === "string" ? value : JSON.stringify(value) ?? "none"; for (let i = 0; i < words.length; i += 1) state = mix(state, words.charCodeAt(i)); return state; };
  const looks = {
    // The same in every run: what kind of thing each function and object is.
    names: () => Object.getOwnPropertyNames(Navigator.prototype).filter((name) => typeof Object.getOwnPropertyDescriptor(Navigator.prototype, name).get === "function").sort().join(),
    native: () => [Function.prototype.toString, navigator.permissions.query, HTMLCanvasElement.prototype.toDataURL, setTimeout, Date.now]
      .map((f) => /\{\s*\[native code\]\s*\}$/.test(Function.prototype.toString.call(f)) && !Object.hasOwn(f, "prototype")),
    illegal: () => { try { Object.getOwnPropertyDescriptor(Navigator.prototype, "userAgent").get.call({}); return "none"; } catch (error) { return error.constructor === TypeError && error.message; } },
    depth: () => { let n = 0; const deeper = () => { n += 1; deeper(); }; try { deeper(); } catch (error) { return error instanceof RangeError && n > 100; } },
    trace: () => { try { null.x; } catch (error) { return error.stack.split("\n").length > 2 && /challenge\.js:\d+:\d+/.test(error.stack); } },
    trap: () => { let read = 0; const error = new Error("x"); Object.defineProperty(error, "stack", { get() { read += 1; return ""; } }); console.debug(error); return read; },
    order: () => { const f = () => {}; return [Object.keys(Object.getOwnPropertyDescriptors(f)), typeof document.all, document.all == null, void 0 === window.chrome]; },
    frame: () => {
      const frame = document.createElement("iframe"); frame.srcdoc = "<p>x"; frame.hidden = true; document.documentElement.append(frame);
      const inside = frame.contentWindow, same = [inside.navigator.userAgent === navigator.userAgent, inside.Function !== Function, inside.self === inside,
        Function.prototype.toString.call(inside.fetch) === Function.prototype.toString.call(fetch), String(inside.Object.getPrototypeOf(inside.document))];
      frame.remove(); return same;
    },
    errors: () => ["", "a b", "<"].map((name) => { try { document.createElement(name); return ""; } catch (error) { return [error.name, error.code, error instanceof DOMException, typeof error.stack]; } }),
    styles: () => ["color-scheme", "accent-color", "backdrop-filter"].map((name) => CSS.supports(name, "initial")),
    media: () => ["(hover: hover)", "(any-pointer: fine)", "(prefers-reduced-motion: reduce)", "(color-gamut: p3)"].map((query) => typeof matchMedia(query).matches),
    codecs: () => ['video/mp4; codecs="avc1.42E01E"', "video/webm; codecs=vp9", "audio/none"].map((type) => MediaSource.isTypeSupported(type) || document.createElement("video").canPlayType(type) !== "" ),
    digest: async () => Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode("own" + seed)))),
    work: () => new Promise((resolve, reject) => {
      const source = `onmessage = async ({ data: { wasm, seed } }) => {
        const { instance } = await WebAssembly.instantiate(wasm, {}); const add = Object.values(instance.exports).find((f) => typeof f === "function");
        let n = 0, state; do { n += 1; state = seed; for (let i = 0; i < 8; i += 1) state = add(Math.imul(state ^ n, 0x5bd1e995), i) ^ (state >>> 13); } while (state & 255);
        postMessage({ n, state, own: [self.constructor.name, typeof importScripts, navigator.userAgent.length > 9] }); close(); };`;
      const address = URL.createObjectURL(new Blob([source], { type: "text/javascript" })), worker = new Worker(address);
      worker.onmessage = ({ data }) => { URL.revokeObjectURL(address); resolve(data); }; worker.onerror = (event) => reject(new Error(event.message));
      fetch("add.wasm").then((response) => response.arrayBuffer()).then((wasm) => worker.postMessage({ wasm, seed }, [wasm]), reject);
    }),
  };
  const varying = {
    canvas: () => {
      const canvas = document.createElement("canvas"); canvas.width = 220; canvas.height = 40;
      const c = canvas.getContext("2d"); c.textBaseline = "top"; c.font = "14px Arial"; c.fillStyle = "#f60"; c.fillRect(100, 1, 62, 20);
      c.fillStyle = "#069"; c.fillText("own text \u{1f603}", 2, 15); c.fillStyle = "rgba(102, 204, 0, 0.7)"; c.fillText("own text", 4, 17);
      const shade = c.createLinearGradient(0, 0, 200, 0); shade.addColorStop(0, "red"); shade.addColorStop(1, "blue"); c.fillStyle = shade;
      c.globalCompositeOperation = "multiply"; c.beginPath(); c.arc(50, 20, 15, 0, Math.PI * 2, true); c.closePath(); c.fill("evenodd");
      const { data } = c.getImageData(0, 0, 220, 40); let state = 1; for (let i = 0; i < data.length; i += 4) state = mix(state, data[i] + data[i + 3]);
      return [state, canvas.toDataURL().length, c.measureText("mmmmmmmmmmlli").width, c.isPointInPath(50, 20)];
    },
    webgl: () => {
      const canvas = document.createElement("canvas"); canvas.width = canvas.height = 16;
      const gl = canvas.getContext("webgl", { preserveDrawingBuffer: true }); if (!gl) return "none";
      const make = (type, source) => { const shader = gl.createShader(type); gl.shaderSource(shader, source); gl.compileShader(shader); return shader; };
      const program = gl.createProgram();
      gl.attachShader(program, make(gl.VERTEX_SHADER, "attribute vec2 at; varying vec2 v; void main() { v = at; gl_Position = vec4(at, 0, 1); }"));
      gl.attachShader(program, make(gl.FRAGMENT_SHADER, "precision mediump float; varying vec2 v; void main() { gl_FragColor = vec4(v * 0.5 + 0.5, sin(v.x * 40.0), 1); }"));
      gl.linkProgram(program); gl.useProgram(program);
      gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
      const at = gl.getAttribLocation(program, "at"); gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      const pixels = new Uint8Array(16 * 16 * 4); gl.readPixels(0, 0, 16, 16, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      const named = gl.getExtension("WEBGL_debug_renderer_info"), high = gl.getShaderPrecisionFormat(gl.FRAGMENT_SHADER, gl.HIGH_FLOAT);
      return [hash(Array.from(pixels)), gl.getSupportedExtensions().length, named && gl.getParameter(named.UNMASKED_RENDERER_WEBGL), gl.getParameter(gl.MAX_VIEWPORT_DIMS)[0],
        gl.getParameter(gl.ALIASED_LINE_WIDTH_RANGE).length, high.precision, gl.getContextAttributes().antialias, gl.getProgramParameter(program, gl.LINK_STATUS)];
    },
    audio: async () => {
      const context = new OfflineAudioContext(1, 5000, 44100), wave = context.createOscillator(), squeeze = context.createDynamicsCompressor();
      wave.type = "triangle"; wave.frequency.value = 10000; squeeze.threshold.value = -50; squeeze.knee.value = 40; squeeze.ratio.value = 12;
      wave.connect(squeeze); squeeze.connect(context.destination); wave.start(0);
      const done = new Promise((resolve) => { context.oncomplete = (event) => resolve(event.renderedBuffer); });
      context.startRendering();
      const sum = (await done).getChannelData(0).slice(4500).reduce((all, value) => all + Math.abs(value), 0);
      return [sum, squeeze.reduction];
    },
    machine: async () => [navigator.userAgent, navigator.platform, navigator.vendor, navigator.hardwareConcurrency, navigator.webdriver, navigator.plugins.length,
      Array.from(navigator.mimeTypes, (type) => type.type + type.enabledPlugin.name), navigator.plugins[0] && navigator.plugins.item(0).filename, screen.orientation && screen.orientation.type,
      (await navigator.permissions.query({ name: "notifications" })).state, Notification.permission, Intl.NumberFormat().resolvedOptions().locale, new Date(2020, 6, 1).toLocaleString(),
      Object.keys(window.chrome || {}), typeof window.chrome?.runtime, performance.memory && performance.memory.jsHeapSizeLimit],
    devices: async () => (await navigator.mediaDevices?.enumerateDevices() ?? []).map(({ kind, label }) => kind + label.length),
    fonts: async () => { await document.fonts.ready; return ["Arial", "Menlo", "No Such Font"].map((name) => document.fonts.check("12px '" + name + "'")); },
    voices: () => new Promise((resolve) => { const now = speechSynthesis.getVoices(); if (now.length) return resolve(now.length); const told = () => resolve(speechSynthesis.getVoices().map((voice) => voice.lang).join().length); speechSynthesis.addEventListener("voiceschanged", told, { once: true }); setTimeout(told, 60); }),
    boxes: () => { const span = document.createElement("span"); span.innerHTML = "<i>mm</i>llii"; span.style.cssText = "position:absolute;font:72px monospace"; document.documentElement.append(span); const { width, height } = span.getBoundingClientRect(), rects = span.getClientRects().length; span.remove(); return [width, height, rects]; },
    clock: () => { const from = performance.now(); let n = 0; while (performance.now() - from < 2) n += 1; return [n, Date.now(), new Date().getTimezoneOffset()]; },
  };
  const run = async (list, sink) => {
    for (const [name, look] of Object.entries(list)) {
      try { sink[name] = await Promise.race([look(), new Promise((_, reject) => setTimeout(reject, 5000, new Error("late")))]); }
      catch (error) { sink[name] = "failed: " + (error && error.name) + " " + (error && error.message); }
    }
    return sink;
  };
  const moves = [];
  for (const type of ["mousemove", "pointerdown", "keydown", "wheel"]) document.addEventListener(type, (event) => moves.push([event.type, event.isTrusted, event.timeStamp]), { passive: true, capture: true });
  document.dispatchEvent(new PointerEvent("pointerdown", { clientX: 4, clientY: 5, pointerType: "mouse", isPrimary: true, bubbles: true }));
  const constant = await run(looks, {}), other = await run(varying, {});
  // The order and the answer, sealed with a key made here.
  const key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]), iv = crypto.getRandomValues(new Uint8Array(12));
  const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify([constant, other, moves])));
  const opened = JSON.parse(new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, key, sealed)));
  let fixed = seed;
  for (const [name, value] of Object.entries(opened[0])) {
    if (typeof value === "string" && value.startsWith("failed")) return send({ error: name + " " + value });
    fixed = step(fixed, hash(value) % 100000);
  }
  for (let at = 0; at < hidden.length; at += 1) fixed = step(fixed, text(at).length);
  answer(fixed, step(fixed, (hash(opened[1]) + new Uint8Array(sealed).at(-1) + String.fromCharCode(...new Uint8Array(sealed.slice(0, 64))).length) % 100000));
})().catch((error) => send({ error: String(error && error.stack) }));
