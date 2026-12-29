"""X-ASR streaming 160 ms (zh-en, punct, int8) through sherpa-onnx 2.0.4: utterance padding and hotwords.

Same flow as stream_online.py (VAD segments of data/segments_zh_*.json, 0.1 s chunks, one stream per
segment, silence + input_finished at the end); only the final text of each segment is scored.

Rows (both Chinese clips):
  greedy, tail T         live flow (stream from onset - 0.5 s), T s of silence at the end
  greedy, lead L         file flow (stream from the segment start), L s of silence first, tail 1.2 s
  beam                   modified_beam_search (4 paths) without hotwords
  beam + hw S            the clip's multilang/hotwords_zh_<clip>.txt, default score S
  beam + negative S      multilang/hotwords_zh_negative.txt (no term is said)

The hotword text is what the app sends (kiku_sherpa::HotwordEncoder::encode over this model's
tokens.txt: Chinese one word-marked character per token, English the fewest pieces, as written /
lower case / capitalised), saved in streaming/hotwords_zh_<list>.xasr.txt.

Scores: multilang/score_zh.py (CER on the meeting, MER on ASCEND) and multilang/hotword_recall.py
(recall, false insertions). Results: results/st-zh-<clip>-xasr160-hotwords.json.

Usage (from asr-bench/): streaming/.venv/Scripts/python.exe streaming/hotwords_xasr.py [--threads 4]
ASR_BENCH_ROOT points at an asr-bench checkout that holds the (untracked) wav files and models.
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

HERE = pathlib.Path(__file__).resolve().parent
ROOT = pathlib.Path(os.environ.get("ASR_BENCH_ROOT") or HERE.parent)
sys.path.insert(0, str(HERE.parent / "multilang"))
sys.path.insert(0, str(HERE.parent / "common"))
from score import edit_ops  # noqa: E402
import score_zh  # noqa: E402
import hotword_recall as hr  # noqa: E402

SR = 16000
CHUNK = 0.1
PREROLL = 0.5
MODEL = ROOT / "streaming/models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05"


def load_wav(path):
    with wave.open(str(path), "rb") as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768.0


def recognizer(threads, beam, score):
    kw = dict(tokens=str(MODEL / "tokens.txt"), encoder=str(MODEL / "encoder.int8.onnx"),
              decoder=str(MODEL / "decoder.onnx"), joiner=str(MODEL / "joiner.int8.onnx"),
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


def mer(texts, ref_text):
    ref = score_zh.tokens(ref_text)
    hyp = score_zh.tokens(" ".join(texts))
    c, *_ = edit_ops(hyp, ref)
    return c / max(1, len(ref))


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
    negative_text = (HERE / "hotwords_zh_negative.xasr.txt").read_text(encoding="utf-8")
    for clip in ("meeting", "ascend"):
        segs_file = f"data/segments_zh_{clip}.json"
        meta = json.loads((ROOT / segs_file).read_text(encoding="utf-8"))
        audio = load_wav(ROOT / meta["wav"])
        segs = meta["segments"]
        ref_text = (ROOT / score_zh.REFS[segs_file]).read_text(encoding="utf-8")
        words = hr.terms(ROOT / f"multilang/hotwords_zh_{clip}.txt")
        negative = hr.terms(ROOT / "multilang/hotwords_zh_negative.txt")
        hw_text = (HERE / f"hotwords_zh_{clip}.xasr.txt").read_text(encoding="utf-8")
        speech = sum(s["end"] - s["start"] for s in segs)
        rows = [
            # name, beam, score, hotwords, tail, lead, preroll
            ("greedy, tail 0.6", False, 0, None, 0.6, 0.0, PREROLL),
            ("greedy, tail 1.2", False, 0, None, 1.2, 0.0, PREROLL),
            ("greedy, tail 2.0", False, 0, None, 2.0, 0.0, PREROLL),
            ("greedy, file, lead 0", False, 0, None, 1.2, 0.0, 0.0),
            ("greedy, file, lead 0.5", False, 0, None, 1.2, 0.5, 0.0),
            ("beam", True, 1.5, None, 1.2, 0.0, PREROLL),
            ("beam + hw 1.5", True, 1.5, hw_text, 1.2, 0.0, PREROLL),
            ("beam + hw 3.0", True, 3.0, hw_text, 1.2, 0.0, PREROLL),
            ("beam + negative 1.5", True, 1.5, negative_text, 1.2, 0.0, PREROLL),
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
            row = {"clip": clip, "name": name, "mer": round(mer(texts, ref_text) * 100, 2),
                   "recall": f"{h}/{n}", "false_insertions": x, "negative_insertions": nx,
                   "rtf": round(busy / speech, 3), "hypothesis": "".join(texts)}
            out.append(row)
            print(json.dumps({k: row[k] for k in ("clip", "name", "mer", "recall", "false_insertions",
                                                  "negative_insertions", "rtf")}, ensure_ascii=False), flush=True)
        (HERE.parent / "results" / f"st-zh-{clip}-xasr160-hotwords.json").write_text(
            json.dumps(out, ensure_ascii=False, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
