"""Live-caption simulator for STREAMING (online) sherpa-onnx models.

Same audio, VAD segments and single-worker real-time clock as common/stream_sim.py, but the
model is fed like a microphone: CHUNK-second pieces arrive at their audio time, and every chunk
the model has enough frames for is decoded right away (no "re-decode from the start"). The text
the model shows after each decode is the live caption. When the VAD closes a segment
(segments[i].ready) the stream gets TAIL seconds of silence plus input_finished, the rest is
decoded, and that text is the segment's final caption. Each segment is a fresh stream that starts
PREROLL before the VAD onset (like the app's partial window).

Metrics (all in seconds, on the simulated real-time clock):
  first_caption      VAD onset -> first non-empty live text of the segment
  live_lag           for every decode that changed the text: (finish time) - (audio time of the
                     newest sample decoded); how far the live caption trails the speaker
  final_latency      speech end (segments[i].end) -> final text available
  occupancy          total decode time / audio duration (> 1 cannot keep up)

Output JSON is compatible with common/score.py (hypothesis) and multilang/score_zh.py.

Usage:
  streaming/.venv/Scripts/python.exe streaming/stream_online.py --model <dir> --kind nemotron \
      --language ja --segments data/segments.json --out results/st-ja-nemotron-560.json
"""
import argparse
import ctypes
import ctypes.wintypes
import json
import pathlib
import statistics
import time
import wave

import numpy as np
import sherpa_onnx

ROOT = pathlib.Path(__file__).resolve().parents[1]
SR = 16000
CHUNK = 0.1
PREROLL = 0.5
TAIL = 1.2


def load_wav(path):
    with wave.open(str(path), "rb") as w:
        data = w.readframes(w.getnframes())
    return np.frombuffer(data, dtype=np.int16).astype(np.float32) / 32768.0


def peak_rss_mb():
    class PMC(ctypes.Structure):
        _fields_ = [("cb", ctypes.wintypes.DWORD), ("PageFaultCount", ctypes.wintypes.DWORD),
                    ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                    ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                    ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                    ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]
    c = PMC()
    c.cb = ctypes.sizeof(PMC)
    k = ctypes.windll.kernel32
    ctypes.windll.psapi.GetProcessMemoryInfo(k.GetCurrentProcess(), ctypes.byref(c), c.cb)
    return round(c.PeakWorkingSetSize / 2**20)


def summary(xs):
    if not xs:
        return None
    xs = sorted(xs)
    return {"mean": round(statistics.mean(xs), 3), "p50": round(xs[len(xs) // 2], 3),
            "p90": round(xs[min(len(xs) - 1, int(len(xs) * 0.9))], 3), "max": round(xs[-1], 3)}


def build(args):
    d = pathlib.Path(args.model)

    def pick(stem, int8=True):
        files = sorted(d.glob(stem + "*.onnx"))
        pref = [p for p in files if (".int8." in p.name) == int8]
        return str((pref or files)[0])

    if args.kind == "paraformer":
        return sherpa_onnx.OnlineRecognizer.from_paraformer(
            tokens=str(d / "tokens.txt"), encoder=pick("encoder"), decoder=pick("decoder"),
            num_threads=args.threads, decoding_method="greedy_search")
    # int8 encoder/joiner; fp32 decoder when shipped (sherpa's usual pairing)
    return sherpa_onnx.OnlineRecognizer.from_transducer(
        tokens=str(d / "tokens.txt"), encoder=pick("encoder"), decoder=pick("decoder", int8=False),
        joiner=pick("joiner"), num_threads=args.threads, decoding_method="greedy_search")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--kind", required=True)
    ap.add_argument("--language", default="")
    ap.add_argument("--segments", default="data/segments.json")
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--out", required=True)
    ap.add_argument("--space", action="store_true", help="join finals with spaces (English)")
    args = ap.parse_args()

    t0 = time.time()
    rec = build(args)
    load_sec = time.time() - t0
    meta = json.loads((ROOT / args.segments).read_text(encoding="utf-8"))
    audio = load_wav(ROOT / meta["wav"])
    segs = meta["segments"]

    def new_stream():
        s = rec.create_stream()
        if args.language:
            s.set_option("language", args.language)
        return s

    # warm-up so the first segment does not pay one-off allocation costs
    w = new_stream()
    w.accept_waveform(SR, audio[: SR * 2])
    w.input_finished()
    while rec.is_ready(w):
        rec.decode_stream(w)

    clock = 0.0          # when the single worker is free
    busy = 0.0
    decode_times = []
    out = []
    for seg in segs:
        st = new_stream()
        start = max(0.0, seg["start"] - PREROLL)
        pos = start
        first = None
        lags = []
        text = ""
        updates = 0

        def drain(arrival, upto):
            nonlocal clock, busy, first, text, updates
            while rec.is_ready(st):
                begin = max(clock, arrival)
                t = time.perf_counter()
                rec.decode_stream(st)
                dt = time.perf_counter() - t
                decode_times.append(dt)
                busy += dt
                clock = begin + dt
                now = rec.get_result(st).strip()
                if now != text:
                    text = now
                    updates += 1
                    lags.append(clock - upto)
                    if first is None and now:
                        first = clock - seg["start"]

        while pos < seg["end"] - 1e-9:
            nxt = min(seg["end"], pos + CHUNK)
            st.accept_waveform(SR, audio[int(pos * SR): int(nxt * SR)])
            drain(nxt, nxt)
            pos = nxt
        # VAD closes the segment at seg["ready"]: flush with silence, finish.
        st.accept_waveform(SR, np.zeros(int(TAIL * SR), dtype=np.float32))
        st.input_finished()
        drain(seg["ready"], seg["end"])
        final = rec.get_result(st).strip()
        out.append({"id": seg["id"], "start": seg["start"], "end": seg["end"],
                    "first_caption": None if first is None else round(first, 3),
                    "final_latency": round(clock - seg["end"], 3),
                    "live_lag_mean": round(statistics.mean(lags), 3) if lags else None,
                    "updates": updates, "final": {"text": final}})

    dur = len(audio) / SR
    all_lags = [o["live_lag_mean"] for o in out if o["live_lag_mean"] is not None]
    result = {
        "model": f"{pathlib.Path(args.model).name} ({args.kind}, lang={args.language or 'auto'})",
        "segments_file": args.segments,
        "threads": args.threads,
        "chunk_sec": CHUNK,
        "load_sec": round(load_sec, 2),
        "occupancy": round(busy / dur, 3),
        "decode_call_sec": summary(decode_times),
        "first_caption_sec": summary([o["first_caption"] for o in out if o["first_caption"] is not None]),
        "live_lag_sec": summary(all_lags),
        "final_latency_from_speech_end_sec": summary([o["final_latency"] for o in out]),
        "peak_rss_mb": peak_rss_mb(),
        "hypothesis": (" " if args.space or args.language == "en" else "").join(o["final"]["text"] for o in out),
        "segments_detail": out,
    }
    pathlib.Path(ROOT / args.out).write_text(json.dumps(result, ensure_ascii=False, indent=1), encoding="utf-8")
    keys = ["model", "occupancy", "first_caption_sec", "live_lag_sec", "final_latency_from_speech_end_sec",
            "decode_call_sec", "peak_rss_mb", "load_sec"]
    print(json.dumps({k: result[k] for k in keys}, ensure_ascii=False))


if __name__ == "__main__":
    main()
