// AudioWorklet: hands the tab audio (downmixed to mono, at the context's own rate) to the
// offscreen document in ~43 ms blocks. Resampling happens there.

declare abstract class AudioWorkletProcessor {
  readonly port: MessagePort;
  abstract process(inputs: Float32Array[][], outputs: Float32Array[][], parameters: Record<string, Float32Array>): boolean;
}
declare function registerProcessor(name: string, ctor: new () => AudioWorkletProcessor): void;

const BLOCK = 2048;

class KikuCapture extends AudioWorkletProcessor {
  private buf = new Float32Array(BLOCK);
  private n = 0;

  process(inputs: Float32Array[][]): boolean {
    const channels = inputs[0];
    if (!channels || channels.length === 0) return true;
    const frames = channels[0].length;
    const k = 1 / channels.length;
    for (let i = 0; i < frames; i++) {
      let s = 0;
      for (const ch of channels) s += ch[i];
      this.buf[this.n++] = s * k;
      if (this.n === BLOCK) {
        this.port.postMessage(this.buf, [this.buf.buffer]);
        this.buf = new Float32Array(BLOCK);
        this.n = 0;
      }
    }
    return true;
  }
}

registerProcessor("kiku-capture", KikuCapture);
