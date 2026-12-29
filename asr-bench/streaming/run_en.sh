#!/usr/bin/env bash
# English streaming candidates on the NASA clip. Run from asr-bench/.
set -u
PY=streaming/.venv/Scripts/python.exe
M=streaming/models
S=data/segments_en_2026-12-15.json
export PYTHONIOENCODING=utf-8
run() { echo "== $*"; $PY streaming/stream_online.py "$@" 2>&1 | grep -v -e "features.cc" -e "in_sample_rate" -e "output_sample_rate" -e '^$'; }
run --model $M/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25 --kind nemotron-en --segments $S --space --out results/st-en-nemotron-en-560.json
run --model $M/sherpa-onnx-nemotron-speech-streaming-en-0.6b-160ms-int8-2026-04-25 --kind nemotron-en --segments $S --space --out results/st-en-nemotron-en-160.json
run --model $M/sherpa-onnx-streaming-zipformer-en-kroko-2025-08-06 --kind zipformer --segments $S --space --out results/st-en-kroko.json
run --model $M/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05 --kind zipformer --segments $S --space --out results/st-en-xasr-160.json
run --model $M/sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05 --kind zipformer --segments $S --space --out results/st-en-xasr-480.json
echo "== scoring"
$PY common/score_en.py results/st-en-*.json
