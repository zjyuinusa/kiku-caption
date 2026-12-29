"""Japanese live captions: current app vs Nemotron streaming (A) vs two-pass (B), same harness.

  current  Parakeet-ja CTC (offline). While speech is open, re-decode from onset-0.5 s every 1 s
           (a tick that finds the worker busy runs as soon as it is free, with the latest audio);
           when the VAD closes the segment, decode it once more as the final. One worker.
  A        Nemotron 3.5 streaming 560 ms only. Live text after every chunk decode; on VAD close,
           flush (silence + input_finished) and that text is the final.
  B        Nemotron streaming for the live text, Parakeet-ja CTC for the final on VAD close.
           B-par: the two models run on separate workers (the app would use two threads).
           B-one: one shared worker (a busy / small CPU; worst case).

All decodes really run; time is a simulated real-time clock (a job starts at max(arrival, worker
free)). Same VAD segments (data/segments.json) as every other bench run.

Metrics per mode:
  cer / cer_kana        finals vs reference (common/score.py)
  first_caption         VAD onset -> first non-empty text on screen
  lag_while_speaking    sampled every 50 ms while the person speaks: now - newest audio the
                        on-screen text covers (time-weighted; includes the wait between refreshes)
  lag_late              the same, only at >= 8 s into a segment (long sentences)
  final_latency         speech end -> final text on screen
  rewrite               share of the final that differs from the last live text (how much the
                        caption "jumps" when it is finalised)
  occupancy             decode time / audio time

Usage (from asr-bench/): streaming/.venv/Scripts/python.exe streaming/compare_ja.py --threads 4
"""
import argparse
import json
import os
import pathlib
import statistics
import sys
import time
import wave

import numpy as np
import psutil
import sherpa_onnx

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "common"))
from score import edit_ops, norm  # noqa: E402

SR = 16000
CHUNK = 0.1
PREROLL = 0.5
TAIL = 1.2
STEP = 1.0
NEMO = ROOT / "streaming/models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11"
PARAKEET = pathlib.Path(os.environ.get("KIKU_CTC_MODEL", ROOT / "parakeet/models/sherpa-onnx-nemo-parakeet-tdt_ctc-0.6b-ja-35000-int8"))


def load_wav(path):
    with wave.open(str(path), "rb") as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0


def summ(xs):
    if not xs:
        return None
    xs = sorted(xs)
    return {"mean": round(statistics.mean(xs), 3), "p50": round(xs[len(xs) // 2], 3),
            "p90": round(xs[min(len(xs) - 1, int(len(xs) * 0.9))], 3), "max": round(xs[-1], 3)}


class Worker:
    def __init__(self):
        self.free = 0.0
        self.busy = 0.0

    def run(self, arrival, fn):
        begin = max(self.free, arrival)
        t = time.perf_counter()
        out = fn()
        dt = time.perf_counter() - t
        self.free = begin + dt
        self.busy += dt
        return begin, self.free, out


class Models:
    def __init__(self, threads):
        self.off = sherpa_onnx.OfflineRecognizer.from_nemo_ctc(
            model=str(PARAKEET / "model.int8.onnx"), tokens=str(PARAKEET / "tokens.txt"), num_threads=threads)
        self.on = sherpa_onnx.OnlineRecognizer.from_transducer(
            tokens=str(NEMO / "tokens.txt"), encoder=str(NEMO / "encoder.int8.onnx"),
            decoder=str(NEMO / "decoder.int8.onnx"), joiner=str(NEMO / "joiner.int8.onnx"), num_threads=threads)

    def offline(self, pcm):
        s = self.off.create_stream()
        s.accept_waveform(SR, pcm)
        self.off.decode_stream(s)
        return s.result.text.strip()

    def stream(self):
        s = self.on.create_stream()
        s.set_option("language", "ja")
        return s


def current(m, audio, seg, w):
    """Returns the on-screen updates [(time, audio_upto, text, is_final)]."""
    ups = []
    start = max(0.0, seg["start"] - PREROLL)
    t = seg["start"] + STEP
    while t < seg["ready"]:
        begin = max(w.free, t)
        upto = min(begin, seg["end"])
        if begin >= seg["ready"]:
            break
        _, done, text = w.run(t, lambda: m.offline(audio[int(start * SR): int(upto * SR)]))
        if text:
            ups.append((done, upto, text, False))
        t = max(t + STEP, done)
    _, done, text = w.run(seg["ready"], lambda: m.offline(audio[int(seg["start"] * SR): int(seg["end"] * SR)]))
    ups.append((done, seg["end"], text, True))
    return ups


def streamed(m, audio, seg, w_live, w_final=None):
    """Nemotron live text; final from Nemotron flush (A) or Parakeet on w_final (B)."""
    ups = []
    st = m.stream()
    pos = max(0.0, seg["start"] - PREROLL)
    text = ""

    def drain(arrival, upto, final=False):
        nonlocal text
        while m.on.is_ready(st):
            _, done, _ = w_live.run(arrival, lambda: m.on.decode_stream(st))
            now = m.on.get_result(st).strip()
            if now != text:
                text = now
                if not final:
                    ups.append((done, upto, now, False))
        return w_live.free

    while pos < seg["end"] - 1e-9:
        nxt = min(seg["end"], pos + CHUNK)
        st.accept_waveform(SR, audio[int(pos * SR): int(nxt * SR)])
        drain(nxt, nxt)
        pos = nxt
    if w_final is None:
        st.accept_waveform(SR, np.zeros(int(TAIL * SR), dtype=np.float32))
        st.input_finished()
        done = drain(seg["ready"], seg["end"], final=True)
        ups.append((max(done, seg["ready"]), seg["end"], m.on.get_result(st).strip(), True))
    else:
        _, done, final = w_final.run(seg["ready"], lambda: m.offline(audio[int(seg["start"] * SR): int(seg["end"] * SR)]))
        ups.append((done, seg["end"], final, True))
    return ups


def measure(segs, all_ups, busy, dur):
    first, lag, late, fin, rew = [], [], [], [], []
    for seg, ups in zip(segs, all_ups):
        shown = [u for u in ups if u[2]]
        if shown:
            first.append(shown[0][0] - seg["start"])
        final = ups[-1]
        fin.append(final[0] - seg["end"])
        t = seg["start"]
        while t <= seg["end"]:
            cov = max([u[1] for u in ups if u[0] <= t and u[2]], default=seg["start"])
            lag.append(t - cov)
            if t - seg["start"] >= 8:
                late.append(t - cov)
            t += 0.05
        live = [u for u in ups if not u[3] and u[2]]
        if live and final[2]:
            a, b = norm(live[-1][2]), norm(final[2])
            if b:
                rew.append(edit_ops(a, b)[0] / len(b))
    return {"first_caption": summ(first), "lag_while_speaking": summ(lag), "lag_late": summ(late),
            "final_latency": summ(fin), "rewrite": summ(rew), "occupancy": round(busy / dur, 3)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--threads", type=int, default=4)
    args = ap.parse_args()
    meta = json.loads((ROOT / "data/segments.json").read_text(encoding="utf-8"))
    audio = load_wav(ROOT / meta["wav"])
    segs = meta["segments"]
    dur = len(audio) / SR
    m = Models(args.threads)
    m.offline(audio[SR * 5: SR * 8])  # warm-up
    s = m.stream()
    s.accept_waveform(SR, audio[SR * 5: SR * 8])
    s.input_finished()
    while m.on.is_ready(s):
        m.on.decode_stream(s)

    results = {}
    for mode in ["current", "A", "B-par", "B-one"]:
        w = Worker()
        wf = Worker() if mode == "B-par" else (w if mode == "B-one" else None)
        all_ups = []
        for seg in segs:
            if mode == "current":
                all_ups.append(current(m, audio, seg, w))
            else:
                all_ups.append(streamed(m, audio, seg, w, wf))
        busy = w.busy + (wf.busy if mode == "B-par" else 0)
        r = measure(segs, all_ups, busy, dur)
        r["model"] = f"ja-{mode}-t{args.threads}"
        r["hypothesis"] = "".join(u[-1][2] for u in all_ups)
        r["segments_file"] = "data/segments.json"
        r["segments_detail"] = [{"id": sg["id"], "start": sg["start"], "end": sg["end"],
                                 "updates": [[round(a, 3), round(b, 3), c, d] for a, b, c, d in u],
                                 "final": {"text": u[-1][2]}} for sg, u in zip(segs, all_ups)]
        out = ROOT / f"results/st-cmp-ja-{mode}-t{args.threads}.json"
        out.write_text(json.dumps(r, ensure_ascii=False, indent=1), encoding="utf-8")
        results[mode] = {k: v for k, v in r.items() if k not in ("hypothesis", "segments_detail")}
        print(json.dumps(results[mode], ensure_ascii=False), flush=True)
    print("peak_rss_mb (both models loaded)", round(psutil.Process().memory_info().peak_wset / 2**20))


if __name__ == "__main__":
    main()
