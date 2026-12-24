// Repository-owned test worklet of tools/first-real-recording.py: a sound whose
// samples are whole parts of 4096, so every machine makes the same ones. It tells
// the page how it stood after each block, once the sound is whole.
class Stairs extends AudioWorkletProcessor {
  static get parameterDescriptors() { return [{ name: "height", defaultValue: 1, minValue: 0, maxValue: 1 }]; }
  constructor({ processorOptions }) {
    super();
    this.state = processorOptions.seed;
    this.length = processorOptions.length;
    this.states = [];
    this.port.onmessage = () => this.port.postMessage({ rate: sampleRate });
  }
  process(_inputs, [[channel]], { height }) {
    for (let i = 0; i < channel.length; i += 1) {
      this.state = (this.state * 31 + currentFrame + i) % 4093;
      channel[i] = this.state / 4096 * height[0];
    }
    this.states.push(this.state);
    if (currentFrame + channel.length >= this.length) this.port.postMessage({ states: this.states });
    return true;
  }
}
registerProcessor("stairs", Stairs);
