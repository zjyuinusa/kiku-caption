#!/usr/bin/env bash
# Streaming-model live-caption runs (serial, 4 threads). Run from asr-bench/.
set -u
PY=streaming/.venv/Scripts/python.exe
M=streaming/models
N560=$M/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11
N160=$M/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-160ms-int8-2026-06-11
ZH=$M/sherpa-onnx-streaming-zipformer-zh-int8-2025-06-30
export PYTHONIOENCODING=utf-8
run() { echo "== $*"; $PY streaming/stream_online.py "$@" 2>&1 | grep -v -e "features.cc" -e "in_sample_rate" -e "output_sample_rate" -e '^$'; }
run --model $N560 --kind nemotron --language ja --segments data/segments.json --out results/st-ja-nemotron-560.json
run --model $N160 --kind nemotron --language ja --segments data/segments.json --out results/st-ja-nemotron-160.json
run --model $N560 --kind nemotron --language zh --segments data/segments_zh_meeting.json --out results/st-zh-meeting-nemotron-560.json
run --model $ZH --kind zipformer --segments data/segments_zh_meeting.json --out results/st-zh-meeting-zipformer.json
run --model $N560 --kind nemotron --language zh --segments data/segments_zh_ascend.json --out results/st-zh-ascend-nemotron-560.json
run --model $ZH --kind zipformer --segments data/segments_zh_ascend.json --out results/st-zh-ascend-zipformer.json
run --model $N560 --kind nemotron --language en --segments data/segments_en_2026-12-15.json --out results/st-en-nemotron-560.json
echo "== scoring"
$PY common/score.py results/st-ja-nemotron-560.json results/st-ja-nemotron-160.json
$PY multilang/score_zh.py results/st-zh-*.json
$PY common/score_en.py results/st-en-nemotron-560.json
echo "== Japanese live captions: current app vs A (Nemotron) vs B (two-pass), 4 and 2 threads"
$PY streaming/compare_ja.py --threads 4
$PY streaming/compare_ja.py --threads 2
echo "== Nemotron hotwords (hotwords/hotwords_136.txt)"
$PY streaming/hotwords_nemo.py --threads 4
$PY streaming/hotwords_nemo.py --threads 4 --written-only
