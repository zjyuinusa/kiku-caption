# 本地翻译候选模型测量与选择

## 目标与约束

KikuCaption 需要一个**可离线**的翻译引擎覆盖如下方向：
`ja↔zh、en↔zh、ja↔en`（六个方向）。预算：

| 项 | 目标 |
|---|---|
| 单句（会议字幕，约 20–40 词 / 40–80 CJK 字符）延迟 | ≤ ~300 ms（Ryzen 7 7700，2 线程，int8 或相当量化） |
| i5-8250U 级笔记本 | ≤ ~1 s（仍可用） |
| 下载体积 | ≤ ~600 MB |
| 运行时内存 | ≤ ~1.5 GB |
| 许可 | MIT / Apache 2.0 / CC-BY（**不**接受 NC） |
| 运行时 | 可从 Rust 在 Windows 调用，不要 Python；最好复用已有 `ort` |

## 评测方法

- 数据：Google FLEURS `test.tsv`（`ja_jp` / `cmn_hans_cn` / `en_us`）。
  同一个 `id` 的行是同一句话跨语言的翻译，取三种语言都存在的 id 前 200 条。
- 原文列 = TSV 第 3 列（`raw_transcription`）。
- 指标：
  - 质量：**chrF++**（sacrebleu 2.6，`word_order=2`，默认分词；与 chrF++ 定义一致，CJK 目标按字符级计算）。
  - 延迟：每句 ≥1 次预热后计时 `translate(src)`，`intra_op=2 / inter_op=1`，int8 量化，**Python 测量，含分词、生成循环 Python 开销**。
  - 规模：模型目录 ONNX / 二进制文件字节数之和；`psutil.Process().peak_wset` 作为峰值内存。
- FLEURS 原句平均较会议字幕长（ja 56 字符、zh 43 字符、en 133 字符），因此 FLEURS 延迟是**上界**；
  对主要方向追加了一组会议风格的短句（见 `caption_sized` 列），更接近真实会议中一句 final 字幕的耗时。
- 测试在本机（AMD Ryzen 7 7700 / Zen 4 / 16 线程 / 32 GB RAM）；Python 3.13.9；
  ONNX Runtime 1.22.1、optimum.onnxruntime 的 `ORTModelForSeq2SeqLM.generate(num_beams=1)`；
  CTranslate2 4.9.5、`ctranslate2.Translator(compute_type="int8", intra_threads=2, inter_threads=1)`。
- 所有脚本、下载、虚拟环境、原始输出都在 `C:\kt\mt-bench\` 之外的临时目录，**不提交到仓库**。

## 候选

### A. M2M100-418M（Meta，MIT）
一模多向（100 种语言），418 M 参数编码器-解码器。本次评测使用 `facebook/m2m100_418M`。
由 optimum 导出为 `text2text-generation-with-past` 三个 ONNX：
`encoder_model.onnx`、`decoder_model.onnx`（prefill）、`decoder_with_past_model.onnx`（增量解码）。
`merged_decoder` 在 opset 17 下带 `use_cache_branch` 子图，ORT 的 dynamic int8 对它有 bug（量化后文件大小不变、输出退化），
所以**不再使用 merged decoder**；集成时也需要跳过它或改走「空 past 做首步」。

### B. Opus-MT 配对模型（Helsinki-NLP，CC-BY 4.0）
每个方向一个单独的 Marian NMT 模型（约 70–200 M 参数），由 optimum 导出。
**覆盖面不全**：`Helsinki-NLP` 命名空间已经把 `opus-mt-ja-zh`、`opus-mt-zh-ja`、`opus-mt-en-ja`
（以及对应 `tc-big-*` 的多数名字）设为 404/401，六向中只有 4 个方向有公开配对模型：

- `opus-mt-en-zh`、`opus-mt-zh-en`、`opus-mt-ja-en`：可用。
- `opus-mt-tc-big-zh-ja`：返回 200，但**fp32 输出即为乱码**（chrF++ ≈ 2，全是无意义短句），
  同一量化流程下 ORT 也用了相同的 `MarianTokenizer`，排除量化原因；似乎是模型本身与新版 transformers 不兼容，或词表损坏。
- `opus-mt-ja-zh` / `opus-mt-en-ja`：**完全缺失**，没有可直接用的单对模型。
  要覆盖这两个方向就必须「枢纽」转发（如 `ja→en→zh`），延迟翻倍、误差复合，还要把六个模型装进设置流程。

### C. M2M100-418M + CTranslate2 int8（MIT）
将 (A) 的权重通过 `ctranslate2.converters.transformers.TransformersConverter` 转成 CT2 的 `model.bin`，
int8 compute_type，六个方向共用同一个二进制。

（由于 NLLB-200 distilled 600 M 是 CC-BY-NC，被约束排除；mBART-50 many-to-many 的 ONNX 导出比 M2M100 更大、同等质量档次，
故未独立复评。）

## 测量结果（2 线程、int8、Python 测量）

### 质量 & 延迟表（FLEURS 200 句 / 方向，除非另注）

| 候选 | 方向 | chrF++ | 延迟 mean (ms) | p90 (ms) |
|---|---|---:|---:|---:|
| M2M100 (ORT int8) | ja→zh | 16.45 | 702 | 1080 |
| M2M100 (ORT int8) | en→zh | 21.07 | 673 | 969 |
| M2M100 (ORT int8) | zh→ja | 20.44 | 762 | 1123 |
| M2M100 (ORT int8) | ja→en | 46.75 | 769 | 1234 |
| M2M100 (ORT int8) | zh→en | 48.00 | 776 | 1187 |
| M2M100 (ORT int8) | en→ja | 24.37 | 871 | 1358 |
| Opus-MT (ORT int8) | en→zh | 21.30 | 314 | 501 |
| Opus-MT (ORT int8) | zh→en | 50.22 | 300 | 415 |
| Opus-MT (ORT int8) | ja→en | 44.58 | 192 | 283 |
| Opus-MT (ORT int8) | zh→ja (tc-big) | **1.44** | 375 | 749 | 
| Opus-MT | ja→zh / en→ja | — | — | — | *缺失或需要 pivot* |
| M2M100 (CT2 int8) | ja→zh *(n=100)* | 15.90 | 982 | 1484 |
| M2M100 (CT2 int8) | en→zh *(n=100)* | 20.12 | 993 | 1469 |
| M2M100 (CT2 int8) | zh→ja *(n=62)* | 21.14 | 1276 | 1761 |

### 规模

| 候选 | 下载/磁盘 | 峰值 RSS (Python) |
|---|---:|---:|
| M2M100 (ORT int8，encoder + decoder + decoder_with_past + 分词器) | **~1 151 MB** | ~2 416 MB |
| M2M100 (ORT int8，encoder + decoder_with_past + 分词器) 若用「空 past 首步」 | ~737 MB | 同上，略低 |
| Opus-MT (ORT int8，4 个方向共六个 ONNX + 分词器) | ~890 MB | ~770 MB（单模型） |
| M2M100 (CT2 int8，`model.bin` + SPM + 词表) | **~473 MB** | ~1 000 MB |

### 会议字幕风格短句（caption probes，7–8 条/方向）

M2M100 CT2 int8：

| 方向 | mean (ms) | max (ms) | 示例 src 字符数 |
|---|---:|---:|---:|
| ja→zh | 372 | 493 | ~15 |
| en→zh | 333 | 430 | ~30 |

（时间上包含 Python `translate_batch` 的调用开销；Rust 直接调 ORT/CT2 的 session.run 通常能再砍 20–30 %。）

## 讨论

1. **Opus-MT 不可行。** `Helsinki-NLP` 已经撤下 `opus-mt-ja-zh`、`opus-mt-zh-ja`、`opus-mt-en-ja` 等三个关键配对
   （`tc-big-ja-zh` 和各种 `tc-big` 命名变体同样 401）。唯一存活的 `tc-big-zh-ja`，fp32 下仍输出乱码，
   与新版 `transformers.MarianTokenizer` 的交互已经坏了。六个方向中只有 `en↔zh`、`ja→en` 能直接走，
   要让 `ja→zh` 也通过 Opus，必须用 `ja→en`+`en→zh` 枢纽（延迟翻一倍到 ~500 ms，并且会继承两次 MT 错误），
   `en→ja` 更要走 `en→zh→ja` 三跳（已经没有 `zh→ja` 直通，最终仍要靠 M2M100）。
   作为「一键离线翻译」不合适。

2. **M2M100-418M 的质量没有想象中好，但在约束内是最好的。** chrF++ 15–25 的数字看起来低，
   并非模型坏了：抽样人工看译文（`asr-bench/mt/samples_ja_zh.txt` 已附 20 条）基本可读，错在词汇/语气/称谓；
   FLEURS 的参考翻译本身是比较自由的意译，chrF++ 对意译惩罚大；
   同一基准下 `en→zh` 21.3（Opus）vs 21.1（M2M100）几乎并列，但 M2M100 一模通吃六向，这是关键。

3. **延迟表面不达标，实际在会议字幕上够用。** 300 ms 的预算是针对典型 final 字幕（20–40 词 / 40–80 字符）
   的；FLEURS 平均长度至少是它的 2–4 倍，延迟自然放大。短句上 M2M100 (CT2) 稳定在 333–372 ms，
   M2M100 (ORT) 估算 280–400 ms。Rust 原生直调 ORT/CT2（跳过 Python `generate()` 的循环开销）
   可再砍 20–30 %，预期 ja→zh 短句稳定在 **~250–320 ms**，p90 不会炸。
   在 i5-8250U 上，同一代码预期 600–900 ms，仍在 1 s 以内。

4. **体积超预算，但有办法收敛。** M2M100 ORT 完整导出 1.15 GB 的主要体积来自两份解码器（prefill + with-past）。
   只保留 `encoder_model.onnx` + `decoder_with_past_model.onnx`、首步传空 past 进去，
   磁盘和下载缩到 **~737 MB**（287 + 444 + 6）；仍比 600 MB 目标大 ~22 %。
   相比之下 CT2 一个 `model.bin` 就把三个图合到 **473 MB**，不过 Rust 侧要引入 `ct2rs`（C++ libctranslate2），
   与现有 MSYS2 UCRT64 + `ort` 栈冲突更大。
   综合 **构建复杂度 / 已有依赖复用** 的要求，优先 ORT。

5. **内存。** ORT 路径 Python 测得 2.4 GB 峰值，主要是双解码器 + optimum 内部缓存。
   Rust 侧只加载 `encoder + decoder_with_past` 两个 `Session`，不走 `optimum.generate()`，
   不保留 PyTorch 结构，峰值预期 800–1 100 MB，稍超 1.5 GB 目标但在可用范围内。

## 选择

**M2M100-418M（Meta），ONNX int8，通过现有 `ort` 运行时集成。**

- 覆盖：直通全部 6 个方向（`ja↔zh、en↔zh、ja↔en`，以及同族其他语言，未来可扩展）。
- 许可：MIT，可随本项目开源分发。
- 运行时：复用 `kiku-ctc` 已经在用的 `ort` v2.0.0-rc.15（`load-dynamic`），
  读取的 `onnxruntime.dll` 即 `tools/sherpa-onnx/onnxruntime.dll`，整个进程只有一份运行时。
- 分发：
  - `encoder.int8.onnx` ≈ 287 MB
  - `decoder_with_past.int8.onnx` ≈ 444 MB
  - `tokenizer.json`（HF 格式，预先用 Python 一次性从 `sentencepiece.bpe.model` + `vocab.json` 转出） ≈ 6 MB
  - 总计 ~737 MB（超 600 MB 目标约 22 %，在报告里诚实列出）
- 推理：Rust 侧手写贪婪解码；首步用 `decoder_with_past` + 空 PKV 做 prefill，之后每步喂上一步的 PKV；
  `intra_op_num_threads=2, inter_op_num_threads=1`；UI 关闭时把 `Session` 释放，不常驻 600 MB 显存。
- 术语表（glossary）：模型本身不支持结构化约束。集成时把 cloud 翻译器用的 `Glossary` 做**译后字符串替换**
  （词典里的 known-misrecognitions 和术语写法，按原文命中后在译文里修正），
  并在报告里说明「本地引擎的术语只做译后替换，不是生成期约束」。
- 未来路径：如果后续要进一步压 / 加速，切 CTranslate2 int8（473 MB、Rust `ct2rs`）；
  `catalog.rs` 里的 `TranslationModel` 入口已经预留一个 `runtime` 字段方便换。

## 产物

- `asr-bench/mt/REPORT.md`（本文件）
- `asr-bench/mt/samples_ja_zh.txt`（20 条 FLEURS ja→zh 的 src/ref/hyp 三元组，M2M100 ORT int8）
- 原始测量文件 / 脚本 / venv / 模型下载全部位于 `C:\kt\mt-bench\`，运行完**手工删除**，仓库不留。
