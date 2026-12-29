#!/usr/bin/env bash
# Chinese streaming candidates, smallest to largest, both Chinese clips. Run from asr-bench/.
set -u
PY=streaming/.venv/Scripts/python.exe
M=streaming/models
export PYTHONIOENCODING=utf-8
run() { echo "== $*"; $PY streaming/stream_online.py "$@" 2>&1 | grep -v -e "features.cc" -e "in_sample_rate" -e "output_sample_rate" -e '^$'; }
for clip in meeting ascend; do
  for pair in "zh-14M:zipformer:sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23" \
              "small-zh-en:zipformer:sherpa-onnx-streaming-zipformer-small-bilingual-zh-en-2023-02-16" \
              "multi-zh-hans:zipformer:sherpa-onnx-streaming-zipformer-multi-zh-hans-2023-12-12" \
              "paraformer-zh-en:paraformer:sherpa-onnx-streaming-paraformer-bilingual-zh-en" \
              "zipformer:zipformer:sherpa-onnx-streaming-zipformer-zh-int8-2025-06-30"; do
    IFS=: read name kind dir <<< "$pair"
    run --model $M/$dir --kind $kind --segments data/segments_zh_$clip.json --out results/st-zh-$clip-$name.json
  done
done
echo "== scoring"
$PY multilang/score_zh.py results/st-zh-*.json
