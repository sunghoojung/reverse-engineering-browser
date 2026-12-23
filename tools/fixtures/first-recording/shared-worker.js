// Repository-owned test worker of tools/first-real-recording.py: one thread for
// every page that asks, with a port for each.
let pages = 0;
self.onconnect = (event) => {
  const [port] = event.ports;
  pages += 1;
  port.onmessage = async ({ data }) => {
    let fixed = data + pages + self.name.length + self.constructor.name.length;
    for (let i = 0; i < 5000; i += 1) fixed = (fixed * 31 + i) % 1000003;
    const { values } = await (await fetch("data.json?seed=" + data)).json();
    for (const value of values) fixed = (fixed * 31 + value) % 1000003;
    const mixed = crypto.getRandomValues(new Uint8Array(4)).length + navigator.hardwareConcurrency + Math.floor(performance.now());
    port.postMessage({ fixed, mixed });
  };
};
