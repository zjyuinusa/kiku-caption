"""Hotwords on Nemotron 3.5 streaming (560 ms, int8) through sherpa-onnx 2.0.4.

Same flow as compare_ja.py "A" (VAD segments of data/segments.json, onset - 0.5 s preroll, 0.1 s
chunks, 1.2 s silence + input_finished at the end) without the timing simulation: only the final
text of each segment matters here.

Rows: greedy; modified_beam_search without hotwords; beam + hotwords_136 at several scores; beam
+ the negative list. Hotword text is cut over tokens.txt into the fewest pieces:
  plain   the term's characters / pieces without the word marker (Japanese pieces in this
          vocabulary carry no marker)
  marked  the app's transducer encoder (kiku_sherpa::HotwordEncoder): a leading "▁" first
  (sherpa-onnx splits unmarked pieces into characters for `cjkchar`, so "plain" is the term one
  character per token, as written and in lower case: what the app sends,
  kiku_sherpa::HotwordEncoder::encode_chars)
  written the same without the lower-case variant (--written-only)

Usage (from asr-bench/): streaming/.venv/Scripts/python.exe streaming/hotwords_nemo.py [--threads 4]
"""
import argparse
import json
import os
import pathlib
import sys
import time
import wave

import numpy as np
import sherpa_onnx

# ASR_BENCH_ROOT: an asr-bench checkout that holds the (untracked) wav and models.
ROOT = pathlib.Path(os.environ.get("ASR_BENCH_ROOT") or pathlib.Path(__file__).resolve().parents[1])
sys.path.insert(0, str(ROOT / "hotwords"))
from scoring import cer_of, hotword_stats, read_hotwords  # noqa: E402

SR = 16000
CHUNK = 0.1
PREROLL = 0.5
TAIL = 1.2
NEMO = ROOT / "streaming/models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11"
MARK = "\u2581"


def load_wav(path):
    with wave.open(str(path), "rb") as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0


def pieces_of(tokens):
    out = set()
    for line in tokens.read_text(encoding="utf-8").splitlines():
        p = line.rsplit(" ", 1)[0]
        if p and not (p.startswith("<") and p.endswith(">")):
            out.add(p)
    return out


def cut(text, pieces, max_len=16):
    n = len(text)
    best = [None] * (n + 1)
    best[n] = []
    for i in range(n - 1, -1, -1):
        for ln in range(min(max_len, n - i), 0, -1):
            p = text[i:i + ln]
            if p in pieces and best[i + ln] is not None:
                cand = [p] + best[i + ln]
                if best[i] is None or len(cand) < len(best[i]):
                    best[i] = cand
    return best[0]


def encode(terms, pieces, marked, lower=True):
    lines = []
    for t in terms:
        forms = [t, t.lower()] if lower else [t]
        seqs = []
        for f in forms:
            c = cut((MARK + f) if marked else f, pieces)
            if c and " ".join(c) not in seqs:
                seqs.append(" ".join(c))
        lines.extend(seqs)
    return "/".join(lines)


def recognizer(threads, beam, score):
    kw = dict(tokens=str(NEMO / "tokens.txt"), encoder=str(NEMO / "encoder.int8.onnx"),
              decoder=str(NEMO / "decoder.int8.onnx"), joiner=str(NEMO / "joiner.int8.onnx"),
              num_threads=threads)
    if beam:
        kw.update(decoding_method="modified_beam_search", max_active_paths=4, hotwords_score=score)
    return sherpa_onnx.OnlineRecognizer.from_transducer(**kw)


def run(rec, audio, segs, hotwords):
    texts, busy = [], 0.0
    for seg in segs:
        st = rec.create_stream(hotwords=hotwords) if hotwords else rec.create_stream()
        st.set_option("language", "ja")
        a = int(max(0.0, seg["start"] - PREROLL) * SR)
        b = int(seg["end"] * SR)
        step = int(CHUNK * SR)
        t = time.perf_counter()
        for i in range(a, b, step):
            st.accept_waveform(SR, audio[i:min(b, i + step)])
            while rec.is_ready(st):
                rec.decode_stream(st)
        st.accept_waveform(SR, np.zeros(int(TAIL * SR), dtype=np.float32))
        st.input_finished()
        while rec.is_ready(st):
            rec.decode_stream(st)
        busy += time.perf_counter() - t
        texts.append(rec.get_result(st).strip())
    return texts, busy


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--written-only", action="store_true", help="only the rows without the lower-case variant")
    args = ap.parse_args()
    meta = json.loads((ROOT / "data/segments.json").read_text(encoding="utf-8"))
    audio = load_wav(ROOT / meta["wav"])
    segs = meta["segments"]
    ref = (ROOT / "data/reference_5min.txt").read_text(encoding="utf-8")
    words = read_hotwords(ROOT / "hotwords/hotwords_136.txt")
    negative = read_hotwords(ROOT / "hotwords/hotwords_negative.txt")
    pieces = pieces_of(NEMO / "tokens.txt")
    speech = sum(s["end"] - s["start"] for s in segs)

    rows = [("greedy", False, 0, None)]
    rows.append(("beam", True, 1.5, None))
    for score in (1.5, 3.0, 5.0):
        rows.append((f"beam+hw plain {score}", True, score, encode(words, pieces, False)))
    rows.append(("beam+hw marked 3.0", True, 3.0, encode(words, pieces, True)))
    rows.append(("beam+neg plain 3.0", True, 3.0, encode(negative, pieces, False)))
    written = [("beam+hw written 1.5", True, 1.5, encode(words, pieces, False, lower=False)),
               ("beam+neg written 1.5", True, 1.5, encode(negative, pieces, False, lower=False))]
    rows = written if args.written_only else rows + written

    out = []
    recs = {}
    for name, beam, score, hw in rows:
        key = (beam, score)
        if key not in recs:
            recs.clear()
            recs[key] = recognizer(args.threads, beam, score)
        texts, busy = run(recs[key], audio, segs, hw)
        hyp = "".join(texts)
        c = cer_of(hyp, ref)
        h = hotword_stats(hyp, ref, words)
        row = {"name": name, "cer": round(c["cer"] * 100, 2), "recall": f'{h["matched"]}/{h["ref_occurrences"]}',
               "false_insertions": h["false_insertions"], "rtf": round(busy / speech, 3), "hotwords": hw,
               "per_word": h["per_word"], "hypothesis": hyp}
        out.append(row)
        print(json.dumps({k: row[k] for k in ("name", "cer", "recall", "false_insertions", "rtf")}, ensure_ascii=False), flush=True)
    out_name = "st-ja-nemotron-hotwords-written.json" if args.written_only else "st-ja-nemotron-hotwords.json"
    (pathlib.Path(__file__).resolve().parents[1] / "results" / out_name).write_text(json.dumps(out, ensure_ascii=False, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
