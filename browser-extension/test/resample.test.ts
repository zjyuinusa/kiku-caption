import { test } from "node:test";
import assert from "node:assert/strict";
import { downmix, floatToInt16, Framer, int16ToBytes, Resampler } from "../src/lib/resample.ts";

function sine(freq: number, rate: number, seconds: number, amp = 0.5): Float32Array {
  const n = Math.round(rate * seconds);
  const out = new Float32Array(n);
  for (let i = 0; i < n; i++) out[i] = amp * Math.sin((2 * Math.PI * freq * i) / rate);
  return out;
}

function rms(x: Float32Array, skip = 0): number {
  let s = 0;
  let n = 0;
  for (let i = skip; i < x.length - skip; i++) {
    s += x[i] * x[i];
    n++;
  }
  return Math.sqrt(s / Math.max(1, n));
}

function resampleAll(r: Resampler, input: Float32Array, chunk: number): Float32Array {
  const parts: number[] = [];
  for (let i = 0; i < input.length; i += chunk) parts.push(...r.push(input.subarray(i, i + chunk)));
  return Float32Array.from(parts);
}

test("48 kHz → 16 kHz keeps the length ratio and a 1 kHz tone", () => {
  const input = sine(1000, 48000, 1);
  const out = resampleAll(new Resampler(48000), input, 4800);
  assert.ok(Math.abs(out.length - 16000) < 40, `got ${out.length}`);
  // Amplitude preserved (0.5 peak → 0.354 rms).
  assert.ok(Math.abs(rms(out, 200) - 0.5 / Math.SQRT2) < 0.01, `rms ${rms(out, 200)}`);
  // Matches a 1 kHz sine at 16 kHz (allowing the filter's group delay is zero for a symmetric kernel).
  const ref = sine(1000, 16000, 1);
  let err = 0;
  for (let i = 200; i < out.length - 200; i++) err = Math.max(err, Math.abs(out[i] - ref[i]));
  assert.ok(err < 0.01, `max error ${err}`);
});

test("tones above the new Nyquist frequency are filtered, not aliased", () => {
  const out = resampleAll(new Resampler(48000), sine(12000, 48000, 0.5), 1024);
  assert.ok(rms(out, 200) < 0.01, `alias rms ${rms(out, 200)}`);
});

test("chunk size does not change the result; 44.1 kHz works", () => {
  const input = sine(440, 44100, 0.5);
  const a = resampleAll(new Resampler(44100), input, 128);
  const b = resampleAll(new Resampler(44100), input, 10000);
  assert.equal(a.length, b.length);
  for (let i = 0; i < a.length; i++) assert.ok(Math.abs(a[i] - b[i]) < 1e-6);
  assert.ok(Math.abs(a.length - 8000) < 40);
});

test("16 kHz input passes through", () => {
  const input = sine(300, 16000, 0.25);
  const out = resampleAll(new Resampler(16000), input, 333);
  for (let i = 100; i < out.length - 100; i++) assert.ok(Math.abs(out[i] - input[i]) < 0.01);
});

test("downmix, int16 conversion and bytes", () => {
  assert.deepEqual(Array.from(downmix([Float32Array.of(1, 0), Float32Array.of(0, 1)])), [0.5, 0.5]);
  assert.deepEqual(Array.from(floatToInt16(Float32Array.of(0, 1, -1, 2, -2, 0.5))), [0, 32767, -32768, 32767, -32768, 16384]);
  const bytes = new Uint8Array(int16ToBytes(Int16Array.of(1, -2)));
  assert.deepEqual(Array.from(bytes), [1, 0, 0xfe, 0xff]);
  assert.throws(() => new Resampler(0));
});

test("Framer emits 100 ms frames and flushes the rest", () => {
  const f = new Framer();
  assert.equal(f.push(new Int16Array(1000)).length, 0);
  const frames = f.push(new Int16Array(2500));
  assert.equal(frames.length, 2);
  assert.equal(frames[0].length, 1600);
  assert.equal(f.flush()?.length, 300);
  assert.equal(f.flush(), null);
});
