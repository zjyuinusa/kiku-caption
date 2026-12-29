# 流式本地模型（日语、中文、英语实时字幕）

结论：日语本地实时字幕改用 **NVIDIA Nemotron 3.5 ASR streaming 0.6B，560 ms，int8**（sherpa-onnx 2.0.4 online transducer），即下表的方案 A。
字幕跟得更紧（说话时的滞后 0.84 s → 0.39 s，final 1.11 s → 0.43 s），CPU 占用约为原来的 1/3，CER 多约 1.1 个百分点（15.87% → 16.98%）。词典热词可用（召回 8/19 → 14/19，CER 降到 15.53%）。

所有 Python 数据都是 `data/136_5min.wav` 对 `data/reference_5min.txt`，同一组 VAD 段（`data/segments.json`，23 段），用 `common/score.py` 打分。
模型与 `.venv` 不入库（`run.sh` 开头有路径）。

## 方案对比（`compare_ja.py`）

模拟实时时钟：一次解码在 max(音频到达, 解码线程空闲) 开始，真跑模型。

- current：现在的 Parakeet-ja CTC，说话时每 1 s 从起点前 0.5 s 整段重解码，段闭合后再解一次作为 final。
- A：只用 Nemotron 流式，每块解码后更新文字；段闭合时补 1.2 s 静音 + input_finished，这时的文字就是 final。
- B：Nemotron 出实时文字，段闭合后再用 Parakeet-ja 解码一次作为 final。B-par 两个模型各一个线程，B-one 共用一个线程。

4 线程：

| 方案 | CER | CER-kana | 首字幕 | 说话时滞后 | 长句（≥8 s）滞后 | final 延迟 | final 改写比例 | 占用（解码/音频） |
|---|---|---|---|---|---|---|---|---|
| current | **15.87%** | 13.25% | 1.19 s | 0.84 s | 1.05 s | 1.11 s | 8.1% | 0.41 |
| **A** | 16.98% | 14.63% | **0.83 s** | **0.39 s** | **0.38 s** | **0.43 s** | 7.7% | **0.15** |
| B-par | 15.87% | 13.25% | 0.84 s | 0.39 s | 0.38 s | 0.85 s | 30.5% | 0.20 |
| B-one | 15.87% | 13.25% | 0.86 s | 0.39 s | 0.38 s | 0.81 s | 30.5% | 0.19 |

2 线程：

| 方案 | CER | 首字幕 | 说话时滞后 | 长句滞后 | final 延迟 | 占用 |
|---|---|---|---|---|---|---|
| current | 15.87% | 1.47 s | 0.99 s | 1.26 s | 1.54 s | 0.56 |
| **A** | 16.98% | 0.87 s | 0.44 s | 0.43 s | 0.50 s | 0.21 |
| B-par | 15.87% | 0.87 s | 0.44 s | 0.43 s | 1.05 s | 0.26 |
| B-one | 15.87% | 1.03 s | 0.45 s | 0.43 s | 1.06 s | 0.26 |

A 的 final 延迟 p50 0.28 s / p90 0.75 s（4 线程）。进程峰值内存：A 约 790 MB。

B 的 CER 与 current 相同，但 final 时约 30% 的文字会被改写（实时看到的是 Nemotron，定稿换成 Parakeet），字幕“跳”得明显，还要多加载一个约 625 MB 的模型。选 A。

## 单模型流式数据（`stream_online.py`，4 线程，0.1 s 一块送入）

| 语言 / 数据 | 模型 | 错误率 | 占用 | 实时滞后（均值） | final 延迟（均值，从说完算起） |
|---|---|---|---|---|---|
| 日语 136_5min | Nemotron 560 ms | CER 16.98% | 0.17 | 0.12 s | 0.44 s |
| 日语 136_5min | Nemotron 160 ms | CER 17.17% | 0.43 | 0.09 s | 0.74 s |
| 英语 en_5min | Nemotron 560 ms | WER 5.74% | 0.13 | 0.08 s | 0.48 s |
| 中文会议 | Nemotron 560 ms | CER 7.87% | 0.21 | 0.17 s | 0.68 s |
| 中文会议 | streaming zipformer zh | CER 4.91% | 0.10 | 0.09 s | 0.53 s |
| 中文 ascend | Nemotron 560 ms | CER 41.64% | 0.13 | 0.22 s | 0.69 s |
| 中文 ascend | streaming zipformer zh | CER 42.67% | 0.06 | 0.17 s | 0.59 s |

160 ms 版本 CPU 多一倍半，CER 不更好，所以用 560 ms。中文、英语后来也换成流式，见下面两节。

## 热词（`hotwords_nemo.py`）

流程同 A（每段从起点前 0.5 s 开流，最后补 1.2 s 静音），不做时间模拟，只看 final。热词表 `hotwords/hotwords_136.txt`（12 个词，参考里出现 19 次），负对照 `hotwords/hotwords_negative.txt`。

Nemotron 的 `modeling_unit` 是 `cjkchar`：没有 `▁` 开头的热词行会被 sherpa 拆成单个字符。模型把拉丁字母输出成小写（`深掘りfm`、`dna`），所以每个词按原写法和小写各给一份。

| 配置 | CER | 召回 | 误插入 | RTF |
|---|---|---|---|---|
| greedy | 16.98% | 8/19 | 0 | 0.168 |
| beam（不带热词） | 16.35% | 8/19 | 0 | 0.222 |
| **beam + 热词 逐字（原写法 + 小写），分 1.5**（应用采用） | **15.53%** | **14/19** | **0** | 0.187 |
| beam + 热词 逐字，分 3.0 | 15.72% | 15/19 | 0 | 0.182 |
| beam + 热词 逐字，分 5.0 | 31.25% | 15/19 | 38 | 0.181 |
| beam + 热词 加 `▁` 标记，分 3.0 | 16.26% | 9/19 | 0 | 0.251 |
| beam + 负对照，分 3.0 | 16.35% | 8/19 | 0 | 0.277 |
| beam + 热词 只按原写法，分 1.5 | 15.72% | 12/19 | 0 | 0.202 |
| beam + 负对照 只按原写法，分 1.5 | 16.35% | 8/19 | 0 | 0.208 |

应用里：词典有热词时 modified beam search + 热词（分 1.5，每个词可写 `词 :2.5`），词典为空时 greedy。

## 应用里的实测（`kiku-cli realtime`，墙钟送入，说话人开启，release，4 线程）

| 配置 | CER | 热词召回 | final p50 / p90 / max | 首个 partial p50 | final 段数 | CPU RTF（多核合计） |
|---|---|---|---|---|---|---|
| 旧：Parakeet-ja CTC（2026-12-15） | 15.58% | — | 1008 / 1423 / 1462 ms | 666 ms | 23 | 3.7 |
| Nemotron，按旧方式「长句自动断句」 | 20.71% | — | 1550 / 3019 / 3586 ms | — | 80 | 3.9 |
| **Nemotron，不断句（采用）** | **16.30%** | 10/19 | **416 / 818 / 949 ms** | 52 ms | 23 | 2.7 |
| **Nemotron + 热词（分 1.5）** | **15.72%** | 12/19，误插入 0 | 436 / 731 / 860 ms | 26 ms | 23 | 3.0 |

final 延迟从 VAD 段的最后一帧算起，含 Silero 判定说完要等的 500 ms 静音。首个 partial 从段起点算起，流从起点前 0.5 s 开始，所以可以很小。

文件转写（`kiku-cli transcribe --mode local`，长句断句开，78 段）：CER 17.03%；带热词 16.45%，召回 14/19，误插入 0。每段前要补 0.5 s 静音，否则流从第一个音节开始会丢掉它（不补时 19.93%）。

## 中文：X-ASR zh-en streaming 160 ms（2026-12-26）

结论：中文本地字幕（实时与文件转写）也改成流式，模型是 **X-ASR zh-en streaming 160 ms，带标点，int8**（`sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05`，icefall Zipformer transducer，与原来的离线 X-ASR 同一家族），换下离线 X-ASR。会议音频上错误率与离线版相当（贪心 4.07% 对 4.44%），中英混说的 ASCEND 差约 3 个点（22.73% 对 19.35%；带热词 21.70% 对 18.62%）；换来的是字幕边说边出、一种语言只用一个模型。

### 候选（`stream_online.py`，4 线程，0.1 s 一块送入；`run_zh_small.sh`、`run_xasr.sh`）

| 模型 | 会议 CER | ASCEND MER | 占用（会议 / ASCEND） | final 延迟均值（会议，从说完算起） |
|---|---|---|---|---|
| **X-ASR streaming 160 ms（采用）** | **4.07%** | 22.73% | 0.136 / 0.121 | 0.57 s |
| X-ASR streaming 480 ms | 4.54% | **21.70%** | 0.059 / 0.048 | 0.49 s |
| X-ASR streaming 960 ms | 4.72% | 22.87% | 0.036 / 0.029 | 0.47 s |
| streaming zipformer zh int8（2025-06-30） | 4.91% | 42.67% | 0.113 / 0.068 | 0.54 s |
| streaming paraformer bilingual zh-en | 5.65% | 29.47% | 0.056 / 0.042 | 0.48 s |
| streaming zipformer multi-zh-hans | 5.65% | 44.13% | 0.074 / 0.045 | 0.50 s |
| streaming zipformer small bilingual zh-en | 6.11% | 32.55% | 0.036 / 0.019 | 0.46 s |
| streaming zipformer zh 14M | 17.22% | 48.83% | 0.036 / 0.020 | 0.46 s |
| Nemotron 3.5 560 ms（`language=zh`） | 7.87% | 41.64% | 0.21 / 0.13 | 0.68 s |
| 对照：离线 X-ASR（`multilang/REPORT.md`，分段重识别） | 4.44% | 19.35% | — | — |

ASCEND 里夹杂的英语，纯中文模型写成同音汉字或丢掉；bilingual 两个模型能写出英语但错得多，X-ASR 最好。160 ms 会议音频最好，480 ms 在 ASCEND 上好 1 个点、CPU 少一半多；按会议场景选 160 ms，且块越小 partial 越跟手。

### 收尾与起始静音、热词（`hotwords_xasr.py`，4 线程）

| 配置 | 会议 CER | 召回 / 误插入 | ASCEND MER | 召回 / 误插入 |
|---|---|---|---|---|
| 实时流程，贪心，收尾补 0.6 s | 5.19% | 11/12 | 24.63% | 16/22 |
| **实时流程，贪心，收尾补 1.2 s（应用默认）** | **4.07%** | 11/12 | **22.73%** | 16/22 |
| 实时流程，贪心，收尾补 2.0 s | 4.07% | — | 22.58% | — |
| 文件流程（从段起点开流），起始不补 | 5.00% | — | 27.27% | 14/22 |
| **文件流程，起始补 0.5 s（应用默认）** | **4.63%** | — | **24.78%** | 15/22 |
| 束搜索（4 路），不带热词 | 4.07% | — | 22.14% | 15/22 |
| **束搜索 + 热词，分 1.5（应用默认）** | 4.26% | **12/12 / 0** | **21.70%** | **17/22 / 0** |
| 束搜索 + 热词，分 3.0 | 4.26% | 12/12 | 21.41% | 17/22 |
| 束搜索 + 无关热词（负对照），分 1.5 | 4.07% | 误插入 0 | 22.14% | 误插入 0 |

- 日语定下的 1.2 s 收尾、0.5 s 起始静音对 X-ASR 同样合适：收尾 0.6 s 时句尾会丢字，2.0 s 没有更好；起始不补时流从第一个音节开始，丢字更多。
- 热词由应用编码（中文逐字带 `▁`，英文按 `tokens.txt` 最少片段，原写法 / 小写 / 首字母大写各一份），编码结果存成 `hotwords_zh_*.xasr.txt` 供 Python 复现。会议音频上 CER 多 0.2 个点（一处同音字），但术语全部召回；ASCEND 错误率和召回都更好；负对照不插入任何词。分 3.0 收益很小，保持 1.5。

### 应用里的实测（`kiku-cli realtime --language zh`，墙钟送入，说话人开启，release，4 线程）

| 音频 / 配置 | 错误率（score_zh.py） | 热词召回 / 误插入 | final p50 / p90 / max | 首个 partial p50 | final 段数 | CPU RTF（多核合计） |
|---|---|---|---|---|---|---|
| 会议，旧：离线 X-ASR 分段（2026-12-15） | CER 3.80% | — | 613 / 741 / 861 ms | 867 ms | 36 | 2.8 |
| **会议，流式 160 ms** | **CER 3.80%** | 12/12 / 0 | 696 / 781 / 858 ms | **645 ms** | 36 | 3.6 |
| 会议，流式 + `hotwords_zh_meeting.txt`（分 1.5） | CER 3.98% | 12/12 / 0 | 725 / 861 / 904 ms | 679 ms | 36 | 4.2 |
| **ASCEND，流式 160 ms** | **MER 21.99%** | 17/22 / 0 | 694 / 845 / 909 ms | 795 ms | 54 | 3.2 |
| ASCEND，流式 + `hotwords_zh_ascend.txt`（分 1.5） | MER 20.53% | 18/22 / 0 | 722 / 859 / 925 ms | 783 ms | 57 | 3.6 |

partial 间隔 p50 约 180 ms。丢弃样本 0，失败段 0，跳过 partial 0。final 延迟比离线版多约 80 ms：段闭合后要把 1.2 s 收尾静音按 160 ms 一块解码完；首个 partial 早约 220 ms。CPU 比离线版高（每 160 ms 解码一次）。

文件转写（`kiku-cli transcribe --mode local --language zh`，长句断句开，与桌面版默认相同）：会议 CER 5.00%（69 段，56 s）、带热词 5.00%、召回 11/12 → 12/12；ASCEND MER 26.98%、带热词 25.22%、召回 14/22 → 15/22；误插入都是 0。长句断句把句子切短，流式模型丢了上下文：关掉断句（`KIKU_SPLIT_SOFT=0 KIKU_SPLIT_HARD=0`）时会议 4.35%、ASCEND 24.78%。与日语相同，文件转写仍按用户的「长句自动断句」设置。

## 英语：Nemotron Speech Streaming EN 0.6B 560 ms（2026-12-27）

结论：英语本地字幕（实时与文件转写）改用 **NVIDIA Nemotron Speech Streaming EN 0.6B，560 ms，int8**（`sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25`，NeMo cache-aware 流式 transducer，只做英语，没有 language 选项），换下离线 Parakeet TDT 0.6B v3。更准、更快、更省 CPU。代价：数字按单词写出（“Twenty Eight”而不是“28”）；大小写与标点正常。

### 候选（`stream_online.py --space`，4 线程，0.1 s 一块送入；`run_en.sh`，NASA 播客 `data/en_5min.wav`，`common/score_en.py`）

| 模型 | WER | 占用 | 实时滞后（均值） | final 延迟（均值，从说完算起） |
|---|---|---|---|---|
| **Nemotron Speech Streaming EN 560 ms（采用）** | **3.04%** | 0.195 | 0.13 s | 0.55 s |
| Nemotron Speech Streaming EN 160 ms | 3.28% | 0.62 | 0.18 s | 1.09 s |
| X-ASR zh-en streaming 160 ms / 480 ms | 3.75% / 3.75% | 0.21 / 0.10 | 0.06 / 0.09 s | 0.57 / 0.45 s |
| streaming zipformer en kroko（2025-08-06） | 5.97% | 0.04 | 0.10 s | 0.33 s |
| Nemotron 3.5 560 ms（多语言，`language=en`） | 5.74% | 0.13 | 0.08 s | 0.48 s |
| 对照：离线 Parakeet TDT 0.6B v3（`multilang/REPORT.md`，`stream_sim` 分段重识别） | 4.45% | 0.32 | — | 0.93 s（p50） |

160 ms 版 CPU 是 560 ms 的三倍，WER 不更好，用 560 ms。

### 收尾与起始静音、热词（`hotwords_nemo_en.py`，4 线程）

模型没有 `bpe.vocab`，sherpa-onnx 不能自己切普通写法的热词，只能由应用按 `tokens.txt` 切好再传。比较两种切法（都按原写法、小写、首字母大写各一份，16 个词 39 条）：

- **fewest**：最少片数（`HotwordEncoder::encode`，X-ASR 用的就是它）。
- **bpe**：SentencePiece BPE 的合并顺序——单字起步，反复合并「合并后片段 id 最小」的相邻对。BPE 词表按合并顺序编号，所以这就是模型自己的切法；与 NVIDIA `tokenizer.json`（Hugging Face `nvidia/nemotron-speech-streaming-en-0.6b`）的 merges 在参考稿和两份热词表的全部 666 个词上完全一致。16 条与 fewest 不同。

| 配置 | WER | 召回（24 次） | 误插入 |
|---|---|---|---|
| 实时流程，贪心，收尾补 0.6 s | 3.04% | 22/24 | 0 |
| **实时流程，贪心，收尾补 1.2 s（应用默认）** | **3.04%** | 22/24 | 0 |
| 实时流程，贪心，收尾补 2.0 s | 3.16% | 22/24 | 0 |
| 文件流程，起始不补 | 5.62% | 20/24 | 0 |
| **文件流程，起始补 0.5 s（应用默认）** | **3.28%** | 22/24 | 0 |
| 束搜索（4 路），不带热词 | 3.04% | 23/24 | 0 |
| 束搜索 + 热词，fewest，分 1.5 | 3.28% | 22/24 | 0 |
| **束搜索 + 热词，bpe，分 1.0（应用默认）** | **3.04%** | **24/24** | 0 |
| 束搜索 + 热词，bpe，分 1.5 | 3.16% | 24/24 | 0 |
| 束搜索 + 热词，bpe，分 2.5 | 3.28% | 24/24 | 0 |
| 束搜索 + 无关热词（负对照），bpe，分 1.0 / 1.5 | 3.04% / 3.04% | 23/24 | 0（负对照词 0） |
| 文件流程从起点前 0.5 s 开流并补 0.5 s 静音，bpe，分 1.0 / 1.5 | 3.28% / 3.28% | 24/24 | 0 |

- 1.2 s 收尾、0.5 s 起始静音同样适用（不补起始静音时丢开头的词，WER 5.62%）。
- fewest 切法重演了 Parakeet v3 的问题（`multilang/REPORT.md` §2）：“Houston We Have a Podcast”的片段与模型输出对不上，“Houston. We have a podcast” 变成 “Houston Have a Podcast”，召回反而降到 22/24。bpe 切法召回 24/24（“Exhibition Seventy Three” → “Expedition Seventy Three”）。
- 分数：bench 里 1.5 只多错 1 个词，但应用实测（下表）里 1.5 让第一段整段塌掉：“astronauts all to let you know what's going on in the world of human spaceflight” 变成 “astronaut spaceflight”（多词热词 “Astronaut Group” 前半匹配上、后半对不上时占住 beam；sherpa-onnx 2.0.4 没有上游的回退修复）。只在特定的段边界上出现：用应用那一段的边界（起点前 0.5 s 开流再补 0.5 s 静音）在 Python 里能复现，分 1.0 时不出现。所以应用对这个模型用 bpe 切法、**默认分 1.0**（`kiku_sherpa::ENGLISH_HOTWORD_SCORE`；日语、中文仍是 1.5，词典里每个词仍可写 `词 :分数`）。

### 应用里的实测（`kiku-cli realtime --language en`，墙钟送入，说话人开启，release，4 线程）

| 配置 | WER（score_en.py） | 热词召回 / 误插入 | final p50 / p90 / max | 首个 partial p50 | final 段数 | CPU RTF（多核合计） |
|---|---|---|---|---|---|---|
| 旧：Parakeet v3 分段（2026-12-15） | 4.33% | — | 985 / 1357 / 1696 ms | 999 ms | 23 | 3.6 |
| **Nemotron EN** | **3.51%** | 22/24 / 0 | **679 / 916 / 1312 ms** | **580 ms** | 23 | 3.0 |
| **Nemotron EN + `hotwords_en.txt`（分 1.0，默认）** | **3.04%** | **24/24 / 0** | 714 / 957 / 1059 ms | 593 ms | 23 | 3.2 |
| Nemotron EN + 热词，分 1.5（未采用） | 4.68% | 24/24 / 0 | 689 / 844 / 863 ms | 579 ms | 23 | 2.8 |

partial 间隔 p50 约 560 ms（一块）。丢弃样本 0，失败段 0。模型加载 2.4–2.9 s。

文件转写（`kiku-cli transcribe --mode local --language en`，长句断句开，65 段，约 53 s）：WER 4.10%、召回 22/24；带热词（分 1.0 与 1.5 结果相同）3.86%、23/24，误插入 0。

## 长段提前定稿：句末标点与短停顿（2026-12-27）

问题：流式模型只在 VAD 闭合段（500 ms 静音）时出 final，连续讲话时一段 15–37 s，灰色 partial 一直变长，翻译（只做 final）跟着晚到。改法（`kiku-speech::local_stream`、`kiku-speech::pause`）：流不重开，在句末标点处（未定稿音频 ≥ 3 s、标点已稳定一块、后面还有字）和长段里的短停顿处（第二个 Silero，阈值 0.85、最短静音 100 ms；未定稿 > 5 s 时 300 ms，> 10 s 时 200 ms）按 token 时间戳把前面的文字定稿成 final。

`kiku-cli realtime`，墙钟送入，说话人开启，release，4 线程，依次单独跑。改前 = 同一个程序关掉两种定稿。段长 = 每条 final 的 end − start；「起点→final」= final 到达的墙钟时刻减去它的音频起点（字幕从开口到定稿要等多久）；final 延迟按 CLI 的定义从段（或定稿）的音频终点算起。tail 都 ≤ 0.4 s、max_queue ≤ 5 块、丢弃样本 0：解码跟得上。

| 音频 | 改前/改后 | final 数 | 段长 均值 / p90 / max (s) | 起点→final p50 / max (s) | final 延迟 p50 / p90 (ms) | 首个 partial p50 (ms) | 错误率 |
|---|---|---|---|---|---|---|---|
| 英语 YouTube 讲解 193 s | 改前 | 13 | 13.1 / 18.5 / 19.0 | 15.6 / 19.4 | 410 / 710 | 237 | — |
| | 改后 | 35 | 4.7 / 7.8 / 11.1 | 5.4 / 12.5 | 844 / 1389 | −101 | — |
| 中文 B 站视频 144 s（背景音乐） | 改前 | 10 | 13.9 / 18.8 / 37.4 | 14.0 / 37.7 | 413 / 718 | −270 | — |
| | 改后 | 30 | 4.6 / 7.7 / 14.0 | 4.6 / 14.7 | 567 / 895 | −285 | — |
| 日语 136_5min | 改前 | 23 | 12.6 / 16.6 / 20.0 | 15.3 / 20.4 | 399 / 784 | 557 | CER 16.79% |
| | 改后 | 61 | 4.8 / 7.5 / 10.2 | 5.9 / 10.7 | 914 / 1204 | −96 | CER 15.67% |
| 中文会议 5 min | 改前 | 35 | 7.5 / 16.5 / 17.3 | 5.6 / 17.6 | 710 / 815 | 645 | CER 3.80% |
| | 改后 | 59 | 4.3 / 7.4 / 13.5 | 5.0 / 14.6 | 766 / 1079 | −189 | CER 3.70% |
| ASCEND 5 min | 改前 | 54 | 3.3 / 6.5 / 16.1 | 3.5 / 16.3 | 714 / 850 | 812 | MER 25.51% |
| | 改后 | 65 | 2.6 / 5.2 / 6.8 | 3.2 / 8.0 | 752 / 952 | 676 | MER 25.22% |
| 英语 NASA 播客 5 min | 改前 | 23 | 11.6 / 17.2 / 18.7 | 12.6 / 19.1 | 675 / 773 | 576 | WER 3.63% |
| | 改后 | 57 | 4.7 / 9.1 / 10.3 | 5.8 / 10.9 | 792 / 1289 | 44 | WER 3.28% |

- 停顿定稿的 final 延迟（约 0.8–1.4 s）比段闭合长：要等流解码过停顿（停顿之后出现 token，最多 0.8 s）。但字幕从开口到定稿的等待从 12–16 s 降到 5–6 s。首个 partial 为负：定稿后的下一句沿用同一个流，第一个字在它的“段”起点之前已经出现。
- 错误率逐次波动约 ±0.5 个点（墙钟切块不同）：136_5min 不定稿的两次是 16.30%、16.55%，这里改前 16.79%。
- 被否掉的做法：在停顿处结束流、后面开新流。136_5min CER 18.4%（新流不补起始静音时 19.7%）：新流没有左侧上下文，阈值 0.85 的“停顿”还会落在词里（促音っ的闭塞），把词切到两个流里。英语 YouTube 上阈值 0.5 的停顿检测几乎不起作用（13 → 17 条 final），0.85 才能切到 6 s 左右。
- 中文会议几乎都是停顿定稿（57/59），日语、英语、视频都两种都有。

## 复现

```sh
cd asr-bench
bash streaming/run.sh
bash streaming/run_zh_small.sh   # 中文流式候选
bash streaming/run_xasr.sh       # X-ASR 三种块长
bash streaming/run_en.sh         # 英语流式候选
streaming/.venv/Scripts/python.exe streaming/hotwords_nemo_en.py  # 英语收尾/起始静音与热词切法
streaming/.venv/Scripts/python.exe streaming/hotwords_xasr.py   # 中文收尾/起始静音与热词
```

需要 `streaming/.venv`（`sherpa-onnx==2.0.4`、numpy、psutil、pykakasi）和 `streaming/models/` 下的模型（Hugging Face `csukuangfj2/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11` 等）。`compare_ja.py` 的 Parakeet-ja 路径写在文件开头。
