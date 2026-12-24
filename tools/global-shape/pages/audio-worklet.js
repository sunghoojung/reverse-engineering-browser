// The end of the audio worklet's module, after walk.js and report.js, whose
// constants no other module sees. A worklet cannot fetch, so its page sends this.
const shape = JSON.stringify(globalShape());
registerProcessor('global-shape', class extends AudioWorkletProcessor {
  constructor() {
    super();
    this.port.postMessage(shape);
  }
  process() {
    return false;
  }
});
