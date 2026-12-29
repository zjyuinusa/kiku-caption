// Tab audio → what KikuCaption expects: 16 kHz, mono, signed 16-bit little-endian.
// A streaming windowed-sinc resampler (low-pass at 0.9 × the output Nyquist frequency, so 48 kHz
// tab audio does not alias into speech), plus downmix and float → int16 helpers.

export const TARGET_RATE = 16_000;

/** Averages channels into one. */
export function downmix(channels: Float32Array[]): Float32Array {
  if (channels.length === 0) return new Float32Array(0);
  if (channels.length === 1) return channels[0].slice();
  const n = channels[0].length;
  const out = new Float32Array(n);
  for (const ch of channels) for (let i = 0; i < n; i++) out[i] += ch[i];
  const k = 1 / channels.length;
  for (let i = 0; i < n; i++) out[i] *= k;
  return out;
}

/** [-1, 1] floats → clamped int16. */
export function floatToInt16(samples: Float32Array): Int16Array {
  const out = new Int16Array(samples.length);
  for (let i = 0; i < samples.length; i++) {
    const x = Math.max(-1, Math.min(1, samples[i]));
    out[i] = x < 0 ? Math.round(x * 32768) : Math.round(x * 32767);
  }
  return out;
}

/** Little-endian bytes of int16 samples (what a binary WebSocket frame carries). */
export function int16ToBytes(samples: Int16Array): ArrayBuffer {
  const buf = new ArrayBuffer(samples.length * 2);
  const view = new DataView(buf);
  for (let i = 0; i < samples.length; i++) view.setInt16(i * 2, samples[i], true);
  return buf;
}

/**
 * Streaming resampler for mono float input. `push` returns the output samples that are complete;
 * the filter keeps enough history between calls that chunking does not change the result.
 */
export class Resampler {
  readonly inRate: number;
  readonly outRate: number;
  private readonly step: number; // input samples per output sample
  private readonly cutoff: number; // normalized to the input rate (cycles/sample)
  private readonly half: number; // filter half-width in input samples
  private buf = new Float32Array(0);
  private base = 0; // absolute input index of buf[0]
  private pos = 0; // absolute input position of the next output sample

  constructor(inRate: number, outRate = TARGET_RATE, zeroCrossings = 16) {
    if (!(inRate > 0 && outRate > 0)) throw new Error("bad sample rate");
    this.inRate = inRate;
    this.outRate = outRate;
    this.step = inRate / outRate;
    this.cutoff = (0.5 * Math.min(1, outRate / inRate)) * 0.9;
    this.half = Math.ceil(zeroCrossings / (2 * this.cutoff));
  }

  push(input: Float32Array): Float32Array {
    const merged = new Float32Array(this.buf.length + input.length);
    merged.set(this.buf);
    merged.set(input, this.buf.length);
    this.buf = merged;
    const end = this.base + this.buf.length; // absolute index after the last input sample
    const out: number[] = [];
    while (this.pos + this.half < end) {
      out.push(this.sample(this.pos));
      this.pos += this.step;
    }
    // Keep what the next outputs still need.
    const keepFrom = Math.max(0, Math.floor(this.pos) - this.half - 1 - this.base);
    if (keepFrom > 0) {
      this.buf = this.buf.slice(keepFrom);
      this.base += keepFrom;
    }
    return Float32Array.from(out);
  }

  private sample(p: number): number {
    const center = Math.floor(p);
    let acc = 0;
    let norm = 0;
    for (let n = center - this.half + 1; n <= center + this.half; n++) {
      const x = n - p;
      const w = this.kernel(x);
      norm += w;
      const i = n - this.base;
      if (i >= 0 && i < this.buf.length) acc += this.buf[i] * w;
    }
    return norm > 0 ? acc / norm : 0;
  }

  /** Blackman-windowed sinc low-pass at `cutoff`. */
  private kernel(x: number): number {
    const fc = this.cutoff;
    const sinc = x === 0 ? 2 * fc : Math.sin(2 * Math.PI * fc * x) / (Math.PI * x);
    const t = (x + this.half) / (2 * this.half);
    if (t < 0 || t > 1) return 0;
    const w = 0.42 - 0.5 * Math.cos(2 * Math.PI * t) + 0.08 * Math.cos(4 * Math.PI * t);
    return sinc * w;
  }
}

/** Collects int16 samples and emits fixed-size frames (100 ms at 16 kHz by default). */
export class Framer {
  private pending: number[] = [];
  private readonly size: number;
  constructor(size = 1_600) {
    this.size = size;
  }

  push(samples: Int16Array): Int16Array[] {
    for (const s of samples) this.pending.push(s);
    const frames: Int16Array[] = [];
    while (this.pending.length >= this.size) {
      frames.push(Int16Array.from(this.pending.splice(0, this.size)));
    }
    return frames;
  }

  flush(): Int16Array | null {
    if (this.pending.length === 0) return null;
    const out = Int16Array.from(this.pending);
    this.pending = [];
    return out;
  }
}
