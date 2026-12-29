#!/usr/bin/env bash
# X-ASR streaming (2026-06-05, zh-en punct int8) at three chunk sizes, both Chinese clips + English.
set -u
PY=streaming/.venv/Scripts/python.exe
M=streaming/models
export PYTHONIOENCODING=utf-8
run() { echo "== $*"; $PY streaming/stream_online.py "$@" 2>&1 | grep -v -e "features.cc" -e "in_sample_rate" -e "output_sample_rate" -e '^$'; }
for ms in 160 480 960; do
  D=$M/sherpa-onnx-x-asr-${ms}ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05
  for clip in meeting ascend; do
    run --model $D --kind zipformer --segments data/segments_zh_$clip.json --out results/st-zh-$clip-xasr-$ms.json
  done
done
echo "== scoring"
$PY multilang/score_zh.py results/st-zh-*-xasr-*.json
