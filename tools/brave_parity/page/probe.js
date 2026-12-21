// Collects the facts listed in facts.py and posts them to the loopback server
// that served this page. It reads; it never overrides anything.
"use strict";

const crossSite = `http://localhost:${location.port}`;
const facts = {};
const wait = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const median = (values) => [...values].sort((a, b) => a - b)[values.length >> 1];

async function collect(name, read, limit = 10000) {
  try {
    facts[name] = await Promise.race([read(), wait(limit).then(() => "timed out")]);
  } catch (error) {
    facts[name] = `threw ${error && error.name}: ${error && error.message}`;
  }
  if (facts[name] === undefined) facts[name] = "undefined";
}

async function sha256(bytes) {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

function primitives(object, names) {
  const result = {};
  for (const name of names) {
    try {
      const value = object[name];
      result[name] = value === null || typeof value !== "object" ? String(value) : Object.prototype.toString.call(value);
    } catch (error) {
      result[name] = `threw ${error.name}`;
    }
  }
  return result;
}

const userAgentFacts = async () => {
  await collect("ua.string", () => navigator.userAgent);
  await collect("ua.appVersion", () => navigator.appVersion);
  await collect("ua.hints.low", () => navigator.userAgentData.toJSON());
  await collect("ua.hints.high", () => navigator.userAgentData.getHighEntropyValues([
    "architecture", "bitness", "formFactors", "fullVersionList", "model", "uaFullVersion", "wow64",
  ]));
  await collect("ua.hints.platformVersion", async () =>
    (await navigator.userAgentData.getHighEntropyValues(["platformVersion"])).platformVersion);
};

const navigatorFacts = async () => {
  await collect("navigator.fields", () => primitives(navigator, [
    "appCodeName", "appName", "cookieEnabled", "doNotTrack", "globalPrivacyControl", "maxTouchPoints",
    "onLine", "pdfViewerEnabled", "platform", "product", "productSub", "vendor", "vendorSub", "webdriver",
  ]));
  await collect("navigator.languages", () => [navigator.language, ...navigator.languages]);
  await collect("navigator.hardwareConcurrency", () => navigator.hardwareConcurrency);
  await collect("navigator.deviceMemory", () => navigator.deviceMemory);
  await collect("navigator.brave", async () => ({
    present: "brave" in navigator,
    isBrave: await navigator.brave.isBrave(),
    prototype: Object.getOwnPropertyNames(Object.getPrototypeOf(navigator.brave)).sort(),
    own: Object.getOwnPropertyNames(navigator.brave).sort(),
    isBraveText: String(navigator.brave.isBrave),
  }));
  await collect("navigator.plugins", () => [...navigator.plugins].map((plugin) =>
    `${plugin.name}|${plugin.filename}|${[...plugin].map((type) => type.type)}`));
  await collect("navigator.pluginCount", () => navigator.plugins.length);
  await collect("navigator.connection", () => navigator.connection
    ? primitives(navigator.connection, ["type", "saveData"]) : "absent");
  await collect("navigator.permissions", async () => {
    const result = {};
    for (const name of ["accelerometer", "background-fetch", "background-sync", "camera", "captured-surface-control",
      "clipboard-read", "clipboard-write", "display-capture", "geolocation", "gyroscope", "idle-detection",
      "keyboard-lock", "local-fonts", "local-network-access", "magnetometer", "microphone", "midi", "nfc",
      "notifications", "payment-handler", "periodic-background-sync", "persistent-storage", "pointer-lock",
      "screen-wake-lock", "speaker-selection", "storage-access", "window-management"]) {
      try {
        result[name] = (await navigator.permissions.query({ name })).state;
      } catch (error) {
        result[name] = error.name;
      }
    }
    result.Notification = window.Notification ? Notification.permission : "absent";
    return result;
  });
  await collect("navigator.mediaDevices", async () =>
    (await navigator.mediaDevices.enumerateDevices()).map((device) => `${device.kind}|${device.label}`));
  await collect("navigator.voices", async () => {
    if (!speechSynthesis.getVoices().length) {
      await Promise.race([new Promise((resolve) => { speechSynthesis.onvoiceschanged = resolve; }), wait(1500)]);
    }
    return speechSynthesis.getVoices().map((voice) => `${voice.name}|${voice.lang}|${voice.localService}`).sort();
  });
  await collect("navigator.storageQuota", async () => (await navigator.storage.estimate()).quota);
  await collect("window.chrome", () => window.chrome ? Object.keys(window.chrome).sort() : "absent");
  await collect("window.ethereum", () => ({
    ethereum: typeof window.ethereum, braveEthereum: typeof window.braveEthereum,
    solana: typeof window.solana, braveSolana: typeof window.braveSolana, cardano: typeof window.cardano,
  }));
};

const screenFacts = async () => {
  await collect("screen.values", () => ({
    ...primitives(screen, ["width", "height", "availWidth", "availHeight", "availLeft", "availTop"]),
    ...primitives(window, ["outerWidth", "outerHeight", "innerWidth", "innerHeight", "screenX", "screenY"]),
  }));
  await collect("screen.color", () => ({
    ...primitives(screen, ["colorDepth", "pixelDepth", "isExtended"]), ratio: devicePixelRatio,
  }));
  await collect("screen.browserUi", () => ({
    width: outerWidth - innerWidth, height: outerHeight - innerHeight,
  }));
  await collect("screen.media", () => {
    const result = {};
    for (const query of ["(prefers-color-scheme: dark)", "(prefers-reduced-motion: reduce)",
      "(prefers-reduced-transparency: reduce)", "(prefers-contrast: more)", "(forced-colors: active)",
      "(color-gamut: p3)", "(dynamic-range: high)", "(hover: hover)", "(pointer: fine)", "(inverted-colors: inverted)",
      "(display-mode: browser)"]) result[query] = matchMedia(query).matches;
    return result;
  });
};

function drawCanvas() {
  const canvas = document.createElement("canvas");
  canvas.width = 240;
  canvas.height = 80;
  const context = canvas.getContext("2d");
  const gradient = context.createLinearGradient(0, 0, 240, 80);
  gradient.addColorStop(0, "#ff6600");
  gradient.addColorStop(1, "#0066ff");
  context.fillStyle = gradient;
  context.fillRect(0, 0, 240, 80);
  context.fillStyle = "#102030";
  context.font = "18px Arial";
  context.fillText("Parity probe \u{1F981} fi", 8, 32);
  context.globalCompositeOperation = "multiply";
  context.fillStyle = "rgb(200, 40, 220)";
  context.beginPath();
  context.arc(150, 45, 28, 0, Math.PI * 2);
  context.fill();
  return canvas;
}

function webgl(kind) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 64;
  return canvas.getContext(kind, { preserveDrawingBuffer: true });
}

const graphicsFacts = async () => {
  await collect("canvas.pixels", async () => {
    const canvas = drawCanvas();
    return sha256(canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data);
  });
  await collect("canvas.dataUrl", () => sha256(new TextEncoder().encode(drawCanvas().toDataURL())));
  await collect("canvas.textMetrics", () => {
    const context = document.createElement("canvas").getContext("2d");
    context.font = "18px Arial";
    const metrics = context.measureText("Parity probe");
    return [metrics.width, metrics.actualBoundingBoxAscent, metrics.actualBoundingBoxDescent];
  });
  for (const kind of ["webgl", "webgl2"]) {
    await collect(`${kind}.identity`, () => {
      const gl = webgl(kind);
      if (!gl) return "no context";
      const info = gl.getExtension("WEBGL_debug_renderer_info");
      return [gl.VENDOR, gl.RENDERER, gl.VERSION, gl.SHADING_LANGUAGE_VERSION,
        ...(info ? [info.UNMASKED_VENDOR_WEBGL, info.UNMASKED_RENDERER_WEBGL] : [])].map((name) => gl.getParameter(name));
    });
    await collect(`${kind}.extensions`, () => webgl(kind)?.getSupportedExtensions() ?? "no extensions");
    await collect(`${kind}.limits`, () => {
      const gl = webgl(kind);
      if (!gl) return "no context";
      const result = {};
      for (const name in gl) {
        if (/^MAX_|^(ALIASED|SUBPIXEL|RED_BITS|DEPTH_BITS|STENCIL_BITS)/.test(name) && typeof gl[name] === "number") {
          const value = gl.getParameter(gl[name]);
          result[name] = value && typeof value === "object" ? [...value].join() : String(value);
        }
      }
      return result;
    });
    await collect(`${kind}.pixels`, async () => {
      const gl = webgl(kind);
      if (!gl) return "no context";
      const program = gl.createProgram();
      for (const [type, source] of [
        [gl.VERTEX_SHADER, "attribute vec2 p; varying vec2 v; void main() { v = p; gl_Position = vec4(p, 0.0, 1.0); }"],
        [gl.FRAGMENT_SHADER, "precision highp float; varying vec2 v; void main() { gl_FragColor = vec4(sin(v.x * 9.7), cos(v.y * 7.3), fract(v.x * v.y * 31.1), 1.0); }"],
      ]) {
        const shader = gl.createShader(type);
        gl.shaderSource(shader, source);
        gl.compileShader(shader);
        gl.attachShader(program, shader);
      }
      gl.bindAttribLocation(program, 0, "p");
      gl.linkProgram(program);
      gl.useProgram(program);
      gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, 0, 1]), gl.STATIC_DRAW);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      const pixels = new Uint8Array(64 * 64 * 4);
      gl.readPixels(0, 0, 64, 64, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      return sha256(pixels);
    });
  }
  await collect("webgpu.adapter", async () => {
    if (!navigator.gpu) return "absent";
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter) return "no adapter";
    return { features: [...adapter.features].sort(), info: primitives(adapter.info, ["vendor", "architecture", "device", "description"]) };
  });
  await collect("audio.samples", async () => {
    const context = new OfflineAudioContext(1, 5000, 44100);
    const oscillator = context.createOscillator();
    oscillator.type = "triangle";
    oscillator.frequency.value = 10000;
    const compressor = context.createDynamicsCompressor();
    oscillator.connect(compressor).connect(context.destination);
    oscillator.start(0);
    const samples = (await context.startRendering()).getChannelData(0);
    return sha256(new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength));
  });
  await collect("fonts.present", () => {
    const span = document.createElement("span");
    span.textContent = "mmmmmmmmmmlli WAy";
    span.style.cssText = "position:absolute;font-size:72px";
    document.getElementById("stage").append(span);
    const width = (family) => { span.style.fontFamily = family; return span.getBoundingClientRect().width; };
    const base = width("monospace");
    const present = ["American Typewriter", "Andale Mono", "Arial", "Arial Black", "Avenir", "Baskerville", "Chalkboard",
      "Cochin", "Comic Sans MS", "Courier New", "Didot", "Futura", "Geneva", "Georgia", "Gill Sans", "Helvetica",
      "Helvetica Neue", "Impact", "Lucida Grande", "Menlo", "Monaco", "Optima", "Palatino", "PingFang SC", "SF Pro",
      "Skia", "Tahoma", "Times New Roman", "Trebuchet MS", "Verdana", "Zapfino", "Arimo", "Roboto", "Segoe UI",
      "JetBrains Mono", "Fira Code"].filter((family) => width(`"${family}", monospace`) !== base);
    span.remove();
    return present;
  });
};

const languageFacts = async () => {
  await collect("js.natives", () => {
    const get = (object, name) => Object.getOwnPropertyDescriptor(object, name)?.get;
    const natives = {
      fetch, eval: globalThis.eval, setTimeout, "Function.prototype.toString": Function.prototype.toString,
      "Math.sin": Math.sin, "Math.random": Math.random, "JSON.stringify": JSON.stringify,
      "Date.now": Date.now, "performance.now": Performance.prototype.now, "crypto.getRandomValues": Crypto.prototype.getRandomValues,
      "canvas.toDataURL": HTMLCanvasElement.prototype.toDataURL, "canvas.getContext": HTMLCanvasElement.prototype.getContext,
      "2d.getImageData": CanvasRenderingContext2D.prototype.getImageData, "2d.fillText": CanvasRenderingContext2D.prototype.fillText,
      "gl.getParameter": WebGLRenderingContext.prototype.getParameter, "gl.readPixels": WebGLRenderingContext.prototype.readPixels,
      "OfflineAudioContext.startRendering": OfflineAudioContext.prototype.startRendering,
      "AudioBuffer.getChannelData": AudioBuffer.prototype.getChannelData, "XMLHttpRequest.send": XMLHttpRequest.prototype.send,
      "WebSocket": WebSocket, "WebAssembly.instantiate": WebAssembly.instantiate, "Intl.DateTimeFormat": Intl.DateTimeFormat,
      "EventTarget.addEventListener": EventTarget.prototype.addEventListener,
      "navigator.userAgent": get(Navigator.prototype, "userAgent"), "navigator.webdriver": get(Navigator.prototype, "webdriver"),
      "navigator.hardwareConcurrency": get(Navigator.prototype, "hardwareConcurrency"),
      "screen.width": get(Screen.prototype, "width"), "document.cookie": get(Document.prototype, "cookie"),
    };
    const result = {};
    for (const [name, value] of Object.entries(natives)) {
      result[name] = typeof value === "function"
        ? `${value.name}/${value.length} ${Function.prototype.toString.call(value)} own:${Reflect.ownKeys(value).map(String)}` : "absent";
    }
    return result;
  });
  await collect("js.stackFormat", async () => {
    const samples = {};
    samples.plain = (function outer() { return (function inner() { return new Error("probe").stack; })(); })();
    samples.eval = (0, eval)("(function evaluated() { return new Error('probe').stack; })()");
    samples.constructor = new Function("return new Error('probe').stack")();
    samples.native = [1].map(function mapped() { return new Error("probe").stack; })[0];
    samples.async = await (async function waiting() { await null; return new Error("probe").stack; })();
    try { null.field; } catch (error) { samples.typeError = error.stack; }
    try { new Function("a b"); } catch (error) { samples.syntaxError = error.stack; }
    try { document.querySelector("["); } catch (error) { samples.dom = error.stack; }
    try { await fetch("bad://"); } catch (error) { samples.fetch = error.stack; }
    try { decodeURIComponent("%"); } catch (error) { samples.uri = error.stack; }
    return samples;
  });
  await collect("js.stackTraceLimit", () => {
    const before = Error.stackTraceLimit;
    Error.stackTraceLimit = 1000000;
    const nested = (depth) => depth ? nested(depth - 1) : new Error("deep").stack.split("\n").length - 1;
    const frames = nested(2000);
    Error.stackTraceLimit = before;
    return { limit: before, own: Object.getOwnPropertyNames(Error).sort(), framesAtDepth2000: frames };
  });
  // Would a capture of the stack inside the browser run a page's own hooks?
  await collect("js.stackHooks", async () => {
    let calls = 0;
    const before = Object.getOwnPropertyDescriptor(Error, "prepareStackTrace");
    Error.prepareStackTrace = () => { calls += 1; return ""; };
    try {
      await (await fetch("/echo?hook")).text();
      drawCanvas().toDataURL();
      Math.sin(1);
      (0, eval)("1");
      new Function("return 1")();
    } finally {
      delete Error.prepareStackTrace;
      if (before) Object.defineProperty(Error, "prepareStackTrace", before);
    }
    return calls;
  });
  await collect("js.recursionDepth", () => {
    const depths = [];
    for (let index = 0; index < 5; index += 1) {
      let depth = 0;
      const recurse = new Function("tick", "return function self() { tick(); self(); }")(() => { depth += 1; });
      try { recurse(); } catch { depths.push(depth); }
    }
    // The first run is interpreted; later ones depend on when V8 optimizes.
    return depths[0];
  });
  await collect("js.engine", () => ({
    wasm: {
      simd: WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11])),
      tailCall: WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0, 10, 6, 1, 4, 0, 18, 0, 11])),
      exceptions: WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0, 10, 8, 1, 6, 0, 6, 64, 25, 11, 11])),
    },
    sharedArrayBuffer: typeof SharedArrayBuffer, crossOriginIsolated, gc: typeof globalThis.gc,
    math: [Math.sin(1e300), Math.tan(-1e300), Math.exp(1), Math.pow(Math.PI, -100), Math.cosh(1), Math.expm1(1), Math.fround(0.1)],
    date: Object.prototype.toString.call(new Date(0).toLocaleString),
  }));
  await collect("js.locale", () => {
    const options = Intl.DateTimeFormat().resolvedOptions();
    return { ...primitives(options, ["calendar", "locale", "numberingSystem"]), number: (1234567.891).toLocaleString(),
      collations: Intl.supportedValuesOf("collation").length, currencies: Intl.supportedValuesOf("currency").length,
      units: Intl.supportedValuesOf("unit").length };
  });
  await collect("js.timeZone", () => Intl.DateTimeFormat().resolvedOptions().timeZone);
};

const surfaceFacts = async () => {
  const realm = describeRealm(window);
  await collect("surface.globals", () => realm.globals);
  await collect("surface.globalOrder", () => realm.globalOrder);
  await collect("surface.interfaces", () => realm.interfaces);
  await collect("surface.css", () => [...getComputedStyle(document.body)].sort());
  await collect("surface.cssSupports", () => {
    const result = {};
    for (const condition of ["selector(:has(a))", "selector(::view-transition)", "(anchor-name: --a)", "(field-sizing: content)",
      "(interpolate-size: allow-keywords)", "(corner-shape: squircle)", "(animation-timeline: scroll())"]) result[condition] = CSS.supports(condition);
    return result;
  });
  await collect("surface.permissionsPolicy", () => document.featurePolicy.features().sort());
  await collect("surface.allowedFeatures", () => document.featurePolicy.allowedFeatures().sort());
  await collect("surface.codecs", () => {
    const video = document.createElement("video");
    const result = {};
    for (const type of ['video/mp4; codecs="avc1.42E01E"', 'video/mp4; codecs="avc1.640028"', 'video/mp4; codecs="hvc1.1.6.L93.B0"',
      'video/mp4; codecs="av01.0.05M.08"', 'video/webm; codecs="vp8"', 'video/webm; codecs="vp9"', 'audio/mp4; codecs="mp4a.40.2"',
      'audio/mp4; codecs="ac-3"', 'audio/mp4; codecs="ec-3"', 'audio/mp4; codecs="flac"', "audio/mpeg", 'audio/webm; codecs="opus"',
      "audio/wav", "application/vnd.apple.mpegurl", "video/ogg"]) {
      result[type] = `${video.canPlayType(type) || "no"}/${MediaSource.isTypeSupported(type)}/${MediaRecorder.isTypeSupported(type)}`;
    }
    return result;
  });
  await collect("surface.webrtcCodecs", () => ({
    video: RTCRtpSender.getCapabilities("video").codecs.map((codec) => `${codec.mimeType} ${codec.sdpFmtpLine ?? ""}`).sort(),
    audio: RTCRtpSender.getCapabilities("audio").codecs.map((codec) => `${codec.mimeType} ${codec.sdpFmtpLine ?? ""}`).sort(),
  }));
  await collect("surface.worker", async () => {
    const worker = new Worker("/worker.js");
    const result = await new Promise((resolve, reject) => {
      worker.onmessage = (event) => resolve(event.data);
      worker.onerror = () => reject(new Error("worker failed"));
    });
    worker.terminate();
    Object.assign(facts, result);
    return "ran";
  });
};

function timed(repeats, run) {
  const times = [];
  for (let index = 0; index < repeats; index += 1) {
    const start = performance.now();
    run();
    times.push(performance.now() - start);
  }
  return Number(median(times).toFixed(3));
}

const timingFacts = async () => {
  await collect("timing.granularityMicroseconds", () => {
    const steps = new Set();
    let previous = performance.now();
    for (let index = 0; index < 400000; index += 1) {
      const now = performance.now();
      if (now !== previous) steps.add(Math.round((now - previous) * 1000));
      previous = now;
    }
    return Math.min(...steps);
  });
  // How long fixed work takes. Everything here is work a page could time.
  await collect("speed.javascript", () => timed(9, () => {
    let hash = 0;
    for (let index = 0; index < 20000000; index += 1) hash = (hash * 31 + index) | 0;
    return hash;
  }));
  let unique = 0; // V8 would answer a repeated text from its compilation cache.
  await collect("speed.interpreted", () => timed(9, () => {
    for (let index = 0; index < 1500; index += 1) new Function(`let a = ${unique++}; for (let i = 0; i < 20; i++) a += i; return a`)();
  }));
  await collect("speed.builtins", () => timed(9, () => {
    const values = Array.from({ length: 60000 }, (_, index) => (index * 7919) % 65537);
    JSON.parse(JSON.stringify([...values].sort((a, b) => a - b)));
    "lorem ipsum dolor ".repeat(4000).replace(/(\w+) (\w+)/g, "$2 $1");
  }));
  await collect("speed.math", () => timed(9, () => {
    let sum = 0;
    for (let index = 0; index < 1000000; index += 1) sum += Math.sin(index) + Math.random();
    return sum;
  }));
  await collect("speed.intl", () => timed(9, () => {
    for (let index = 0; index < 300; index += 1) new Intl.DateTimeFormat("en-US").format(index);
  }));
  await collect("speed.dom", () => timed(9, () => {
    const stage = document.getElementById("stage");
    for (let index = 0; index < 4000; index += 1) {
      const node = document.createElement("div");
      node.className = `row${index % 7}`;
      node.textContent = String(index);
      stage.append(node);
    }
    stage.getBoundingClientRect();
    stage.offsetHeight;
    stage.replaceChildren();
  }));
  await collect("speed.navigatorReads", () => timed(9, () => {
    for (let index = 0; index < 20000; index += 1) { navigator.userAgent; navigator.hardwareConcurrency; screen.width; }
  }));
  await collect("speed.canvasReadback", () => {
    const canvas = drawCanvas();
    return timed(9, () => { for (let index = 0; index < 20; index += 1) canvas.toDataURL(); });
  });
  await collect("speed.webglParameter", () => {
    const gl = webgl("webgl");
    return timed(9, () => { for (let index = 0; index < 200000; index += 1) gl.getParameter(gl.MAX_TEXTURE_SIZE); });
  });
  await collect("speed.webAssembly", () => {
    // One function, f(n): count n down to zero.
    const module = new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 6, 1, 96, 1, 127, 1, 127, 3, 2, 1, 0,
      7, 5, 1, 1, 102, 0, 0, 10, 18, 1, 16, 0, 3, 64, 32, 0, 65, 1, 107, 34, 0, 13, 0, 11, 32, 0, 11]));
    const { f } = new WebAssembly.Instance(module).exports;
    return timed(9, () => f(20000000));
  });
  await collect("speed.fetch", async () => {
    const times = [];
    for (let index = 0; index < 40; index += 1) {
      const start = performance.now();
      await (await fetch(`/echo?${index}`)).text();
      times.push(performance.now() - start);
    }
    return Number(median(times).toFixed(3));
  });
};

const networkFacts = async () => {
  // The server writes down what each of these looked like on the wire.
  await fetch("/echo?kind=fetch");
  await fetch("/echo?kind=post", { method: "POST", headers: { "Content-Type": "application/json", "X-Probe": "1" }, body: "{}" });
  await fetch(`${crossSite}/echo?kind=cross-site`).then((response) => response.text());
  await new Promise((resolve) => {
    const request = new XMLHttpRequest();
    request.onloadend = resolve;
    request.open("GET", "/echo?kind=xhr");
    request.send();
  });
  await new Promise((resolve) => {
    const image = new Image();
    image.onload = image.onerror = resolve;
    image.src = "/echo?kind=image";
  });
  await new Promise((resolve) => {
    const frame = document.createElement("iframe");
    frame.onload = resolve;
    frame.src = `${crossSite}/echo?kind=frame`;
    document.getElementById("stage").append(frame);
  });
  navigator.sendBeacon("/echo?kind=beacon", "x");
  await Promise.race([wait(3000), new Promise((resolve) => {
    const socket = new WebSocket(`ws://${location.host}/echo?kind=websocket`);
    socket.onclose = socket.onerror = resolve;
  })]);
  // The listener reads the ClientHello and hangs up, so this always fails.
  const tlsPort = await (await fetch("/tls-port")).text();
  await Promise.race([wait(3000), fetch(`https://localhost:${tlsPort}/`).catch(() => {})]);
  // Shields blocks by its filter lists. The paths are ones public lists name;
  // the server on the other side of them is this one.
  await collect("shields.blocking", async () => {
    const result = {};
    for (const [site, origin] of [["same-site", ""], ["cross-site", crossSite]]) {
      for (const path of ["/plain/library.js", "/script/su.js", "/ad-m.js", "/apu.php.js?zoneid=1", "/all-for-adsense/unit.js"]) {
        result[`${site} ${path}`] = await new Promise((resolve) => {
          const script = document.createElement("script");
          script.onload = () => resolve("loaded");
          script.onerror = () => resolve("blocked");
          script.src = `${origin}${path}`;
          document.head.append(script);
        });
      }
    }
    result.elementHidden = getComputedStyle(document.getElementById("bait")).display === "none";
    return result;
  });
  await collect("network.referrer", async () => (await (await fetch(`${crossSite}/referrer`)).json()));
};

(async () => {
  await collect("page.state", () => ({ visibility: document.visibilityState, secure: isSecureContext, protocol: performance.getEntriesByType("navigation")[0].nextHopProtocol }));
  // Timing first, before the other facts fill caches and heaps.
  await timingFacts();
  await userAgentFacts();
  await navigatorFacts();
  await screenFacts();
  await graphicsFacts();
  await languageFacts();
  await surfaceFacts();
  await networkFacts();
  // Last, because Brave may answer it with a permission question.
  await collect("media.widevine", async () => {
    const access = await navigator.requestMediaKeySystemAccess("com.widevine.alpha",
      [{ initDataTypes: ["cenc"], videoCapabilities: [{ contentType: 'video/webm; codecs="vp9"' }] }]);
    return access.keySystem;
  }, 2000);
  await fetch("/result", { method: "POST", body: JSON.stringify(facts) });
  document.getElementById("status").textContent = "Done.";
})();
