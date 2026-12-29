"""Nemotron English streaming 560 ms (int8) through sherpa-onnx 2.0.4: utterance padding and hotwords.

Same flow as stream_online.py (VAD segments of data/segments_en_2026-12-15.json, 0.1 s chunks, one
stream per segment, silence + input_finished at the end); only the final text of each segment is
scored, joined with spaces.

The model ships no bpe.vocab, so sherpa-onnx cannot cut plain hotwords itself; they are sent as
pieces of tokens.txt. Two cuts are compared, each for the term as written, lower case and
capitalised (what kiku_sherpa::HotwordEncoder does):
  fewest   the fewest pieces (HotwordEncoder::encode; what hurt Parakeet v3, multilang/REPORT.md §2)
  bpe      SentencePiece BPE: merge the adjacent pair whose merged piece has the lowest id, until
           none is left. For this model that is exactly NVIDIA's tokenizer (tokenizer.json merges;
           same on every word of the reference and the hotword lists), so the hotword is spelled
           the way the model writes it.

Rows:
  greedy, tail T         live flow (stream from onset - 0.5 s), T s of silence at the end
  greedy, file, lead L   file flow (stream from the segment start), L s of silence first
  beam                   modified_beam_search (4 paths) without hotwords
  beam + <cut> S         multilang/hotwords_en.txt, default score S
  beam + negative        multilang/hotwords_en_negative.txt (no term is said), bpe cut
  file flow from onset - 0.5   both paddings at once (preroll audio and lead silence), as the app's
                         whole-buffer re-decode after a cut does

Scores: common/score_en.py's normalisation (WER) and multilang/hotword_recall.py (recall, false
insertions). Results: results/st-en-nemotron-en-hotwords.json.

Usage (from asr-bench/): streaming/.venv/Scripts/python.exe streaming/hotwords_nemo_en.py [--threads 4]
ASR_BENCH_ROOT points at an asr-bench checkout that holds the (untracked) wav file and model.
"""
import argparse
import json
import os
import pathlib
import sys
import time
import wave

import jiwer
import numpy as np
import sherpa_onnx

HERE = pathlib.Path(__file__).resolve().parent
ROOT = pathlib.Path(os.environ.get("ASR_BENCH_ROOT") or HERE.parent)
sys.path.insert(0, str(HERE.parent / "multilang"))
sys.path.insert(0, str(HERE.parent / "common"))
import hotword_recall as hr  # noqa: E402
import score_en  # noqa: E402
from score import strip_labels  # noqa: E402

SR = 16000
CHUNK = 0.1
PREROLL = 0.5
MODEL = ROOT / "streaming/models/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25"
SEGMENTS = "data/segments_en_2026-12-15.json"
MARK = "\u2581"


def load_tokens():
    ids = {}
    for ln in (MODEL / "tokens.txt").read_text(encoding="utf-8").splitlines():
        piece, i = ln.rsplit(" ", 1)
        if not (piece.startswith("<") and piece.endswith(">")):
            ids[piece] = int(i)
    return ids


def cut_fewest(text, ids):
    n, longest = len(text), max(len(p) for p in ids)
    best = [None] * (n + 1)
    best[n] = []
    for i in range(n - 1, -1, -1):
        for ln in range(min(longest, n - i), 0, -1):
            piece = text[i:i + ln]
            if piece in ids and best[i + ln] is not None and (best[i] is None or len(best[i + ln]) + 1 < len(best[i])):
                best[i] = [piece] + best[i + ln]
    return best[0]


def cut_bpe(text, ids):
    s = list(text)
    if any(c not in ids for c in s):
        return None
    while True:
        cand = [(ids[s[k] + s[k + 1]], k) for k in range(len(s) - 1) if s[k] + s[k + 1] in ids]
        if not cand:
            return s
        _, k = min(cand)
        s[k:k + 2] = [s[k] + s[k + 1]]


def encode(path, ids, cut):
    out = []
    for term in hr.terms(path):
        words = term.split()
        lower = [w.lower() for w in words]
        forms = [words, lower, [lower[0].capitalize()] + lower[1:]]
        for form in forms:
            pieces = []
            for w in form:
                p = cut(MARK + w, ids)
                if p is None:
                    break
                pieces += p
            else:
                line = " ".join(pieces)
                if line not in out:
                    out.append(line)
    return "/".join(out), len(out)


def load_wav(path):
    with wave.open(str(path), "rb") as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0


def recognizer(threads, beam, score):
    kw = dict(tokens=str(MODEL / "tokens.txt"), encoder=str(MODEL / "encoder.int8.onnx"),
              decoder=str(MODEL / "decoder.int8.onnx"), joiner=str(MODEL / "joiner.int8.onnx"),
              num_threads=threads, decoding_method="modified_beam_search" if beam else "greedy_search")
    if beam:
        kw.update(max_active_paths=4, hotwords_score=score)
    return sherpa_onnx.OnlineRecognizer.from_transducer(**kw)


def run(rec, audio, segs, hotwords, tail, lead, preroll):
    texts, busy = [], 0.0
    for seg in segs:
        st = rec.create_stream(hotwords) if hotwords else rec.create_stream()
        a = int(max(0.0, seg["start"] - preroll) * SR)
        b = int(seg["end"] * SR)
        t = time.perf_counter()
        if lead:
            st.accept_waveform(SR, np.zeros(int(lead * SR), dtype=np.float32))
        for i in range(a, b, int(CHUNK * SR)):
            st.accept_waveform(SR, audio[i:min(b, i + int(CHUNK * SR))])
            while rec.is_ready(st):
                rec.decode_stream(st)
        st.accept_waveform(SR, np.zeros(int(tail * SR), dtype=np.float32))
        st.input_finished()
        while rec.is_ready(st):
            rec.decode_stream(st)
        busy += time.perf_counter() - t
        texts.append(rec.get_result(st).strip())
    return texts, busy


def wer(texts, ref_words):
    hyp = score_en.norm_words(" ".join(texts))
    return jiwer.wer(" ".join(ref_words), " ".join(hyp))


def recall(texts, ref_text, words):
    ref = hr.norm(hr.strip_labels(ref_text))
    hyp = hr.norm(" ".join(texts))
    total = hit = extra = 0
    for w in words:
        rc, hc = hr.count(ref, hr.norm(w)), hr.count(hyp, hr.norm(w))
        total, hit, extra = total + rc, hit + min(rc, hc), extra + max(0, hc - rc)
    return hit, total, extra


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--threads", type=int, default=4)
    args = ap.parse_args()
    ids = load_tokens()
    meta = json.loads((ROOT / SEGMENTS).read_text(encoding="utf-8"))
    audio = load_wav(ROOT / meta["wav"])
    segs = meta["segments"]
    ref_text = (ROOT / "data/en_reference_5min.txt").read_text(encoding="utf-8")
    ref_words = score_en.norm_words(strip_labels(ref_text))
    words = hr.terms(ROOT / "multilang/hotwords_en.txt")
    negative = hr.terms(ROOT / "multilang/hotwords_en_negative.txt")
    fewest, n_fewest = encode(ROOT / "multilang/hotwords_en.txt", ids, cut_fewest)
    bpe, n_bpe = encode(ROOT / "multilang/hotwords_en.txt", ids, cut_bpe)
    neg, _ = encode(ROOT / "multilang/hotwords_en_negative.txt", ids, cut_bpe)
    print(f"hotword sequences: fewest {n_fewest}, bpe {n_bpe}; cuts differ on "
          f"{sum(a != b for a, b in zip(fewest.split('/'), bpe.split('/')))} lines", flush=True)
    speech = sum(s["end"] - s["start"] for s in segs)
    rows = [
        # name, beam, score, hotwords, tail, lead, preroll
        ("greedy, tail 0.6", False, 0, None, 0.6, 0.0, PREROLL),
        ("greedy, tail 1.2", False, 0, None, 1.2, 0.0, PREROLL),
        ("greedy, tail 2.0", False, 0, None, 2.0, 0.0, PREROLL),
        ("greedy, file, lead 0", False, 0, None, 1.2, 0.0, 0.0),
        ("greedy, file, lead 0.5", False, 0, None, 1.2, 0.5, 0.0),
        ("beam", True, 1.5, None, 1.2, 0.0, PREROLL),
        ("beam + fewest 1.5", True, 1.5, fewest, 1.2, 0.0, PREROLL),
        ("beam + bpe 1.0", True, 1.0, bpe, 1.2, 0.0, PREROLL),
        ("beam + bpe 1.5", True, 1.5, bpe, 1.2, 0.0, PREROLL),
        ("beam + bpe 2.5", True, 2.5, bpe, 1.2, 0.0, PREROLL),
        ("beam + negative bpe 1.0", True, 1.0, neg, 1.2, 0.0, PREROLL),
        ("beam + negative bpe 1.5", True, 1.5, neg, 1.2, 0.0, PREROLL),
        # The app's re-decode of a long first segment: the stream from onset - 0.5 s plus 0.5 s of
        # silence. At 1.5 this one collapsed in kiku-cli realtime ("astronauts all to let you know
        # what's going on in the world of human spaceflight" -> "astronaut spaceflight").
        ("file flow from onset - 0.5, bpe 1.0", True, 1.0, bpe, 1.2, 0.5, PREROLL),
        ("file flow from onset - 0.5, bpe 1.5", True, 1.5, bpe, 1.2, 0.5, PREROLL),
    ]
    out, recs = [], {}
    for name, beam, score, hw, tail, lead, preroll in rows:
        key = (beam, score)
        if key not in recs:
            recs.clear()
            recs[key] = recognizer(args.threads, beam, score)
        texts, busy = run(recs[key], audio, segs, hw, tail, lead, preroll)
        h, n, x = recall(texts, ref_text, words)
        _, _, nx = recall(texts, ref_text, negative)
        row = {"name": name, "wer": round(wer(texts, ref_words) * 100, 2), "recall": f"{h}/{n}",
               "false_insertions": x, "negative_insertions": nx, "rtf": round(busy / speech, 3),
               "hypothesis": " ".join(texts)}
        out.append(row)
        print(json.dumps({k: row[k] for k in ("name", "wer", "recall", "false_insertions",
                                              "negative_insertions", "rtf")}, ensure_ascii=False), flush=True)
    (HERE.parent / "results" / "st-en-nemotron-en-hotwords.json").write_text(
        json.dumps({"hotwords_fewest": fewest, "hotwords_bpe": bpe, "rows": out}, ensure_ascii=False, indent=1),
        encoding="utf-8")


if __name__ == "__main__":
    main()
