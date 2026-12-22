// Repository-owned worker of tools/first-real-recording.py.
onmessage = (event) => {
  let fixed = event.data;
  let mixed = event.data;
  for (let i = 0; i < 1000000; i += 1) fixed = (fixed * 31 + i) % 1000003;
  for (let i = 0; i < 500; i += 1) {
    mixed = (mixed * 31 + Math.floor(Math.random() * 1000) + (Date.now() % 1000)) % 1000003;
  }
  postMessage({ fixed, mixed });
};
