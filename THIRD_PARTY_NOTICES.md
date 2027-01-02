# 第三方依赖与许可证（Third-Party Notices）

KikuCaption 使用以下第三方组件。各组件版权归其作者所有，按其各自许可证提供。本文件为发布随附声明。⚠ **重要许可证提示见文末「FFmpeg 与分发义务」。**

## 主程序（`KikuCaption.exe`，Tauri 2）

| 组件 | 版本 | 许可证 |
|---|---|---|
| Tauri / tao / wry | 2.13.0 / 0.38.0 / 0.58.2 | MIT OR Apache-2.0 |
| webview2-com、windows | 0.39.1 / 0.62.2 | MIT OR Apache-2.0 |
| `WebView2Loader.dll`（Microsoft Edge WebView2 SDK，随包发布） | 随 webview2-com-sys | BSD-3-Clause（Microsoft WebView2 SDK 许可） |
| tokio / tokio-util | 1.54.1 / 0.7.20 | MIT |
| reqwest（native-tls，Windows SChannel） | 0.12.28 | MIT OR Apache-2.0 |
| rusqlite（bundled SQLite） | 0.37.0 | MIT（SQLite 本体属公有领域） |
| wasapi / hound | 0.28.0 / 3.5.1 | MIT / Apache-2.0 |
| serde / serde_json / chrono / uuid / tracing / sha2 | 见 Cargo.lock | MIT OR Apache-2.0 |
| png（开始会议时的屏幕/窗口缩略图） | 0.18.1 | MIT OR Apache-2.0 |
| tar / filetime（解开模型发布包 `.tar.bz2`，只取目录里列出的文件） | 0.4.47 / 0.2.30 | MIT OR Apache-2.0 |
| bzip2 / libbz2-rs-sys（纯 Rust 的 bzip2 解压） | 0.6.1 / 0.2.8 | MIT OR Apache-2.0 / bzip2-1.0.6 |
| ort / ort-sys（日语离线 CTC 的热词识别与本地翻译，`load-dynamic`，运行时加载随包的 `onnxruntime.dll`，不另带运行库） | 2.0.0-rc.15 | MIT OR Apache-2.0 |
| tokenizers（本地翻译读取 Hugging Face `tokenizer.json`） | 0.21.4 | Apache-2.0 |
| fxtranslate（`gregtatum/translations` 的 Rust 引擎，原生运行 Firefox 翻译模型；源码复制到 `rust/vendor/fxtranslate/`，只改了 `src/gemmology_shim.cpp` 的 64 字节对齐分配以适配 Windows GNU，见 `PATCH.md`） | 0.5.1 | MPL-2.0 |
| gemmology / xsimd（fxtranslate 自带的 int8 SIMD 内核与头文件，位于 `rust/vendor/fxtranslate/vendor/`） | gemmology 0.1 / xsimd（随 fxtranslate 0.5.1） | MIT / BSD-3-Clause |
| realfft / rustfft（日语离线 CTC 热词识别的 fbank 前端） | 3.5.1 / 6.4.1 | MIT / MIT OR Apache-2.0 |
| tinyasr（`dkaraush/tinyasr`，INT4 Zipformer 轻量本地识别；运行时读取 `.tzf` 模型文件；源码复制到 `rust/vendor/tinyasr/`，只增加了实时字幕用的 `Transcription::preview`，见其中的 `PATCH.md`） | git `c2e03f2` | Apache-2.0 |
| flate2（下载 `.tzf.gz` 模型后在本地解压；miniz_oxide 纯 Rust 后端） | 1 | MIT OR Apache-2.0 |
| Svelte（前端，编译后嵌入 exe） | 5.60.2 | MIT |
| @tauri-apps/api | 2.13.0 | MIT OR Apache-2.0 |
| zip（下载后解压 VB-CABLE 安装包；不随包携带驱动） | 2.6.1 | MIT |
| zopfli（zip 的 `deflate` 特性带入） | 0.8.4 | Apache-2.0 |
| tauri-plugin-global-shortcut（按键同传热键） | 2.4.1 | Apache-2.0 OR MIT |
| global-hotkey（global-shortcut 插件的底层实现） | 0.8.0 | Apache-2.0 OR MIT |
| tokio-tungstenite（实时同传 WebSocket，`native-tls`） | 0.30.0 | MIT |
| tungstenite（tokio-tungstenite 的协议实现） | 0.30.0 | MIT OR Apache-2.0 |
| futures-util（WebSocket 读写分离） | 0.3.34 | MIT OR Apache-2.0 |
| libloading（运行时加载 sherpa-onnx 与 Azure 语音 SDK 的 DLL） | 0.8.9 | ISC |

按键同传新增依赖的版本取自 `rust/Cargo.lock`，许可证取自各版本 `Cargo.toml` 的 `license` 字段（2026-12-16 核对）。

VB-CABLE（VB-Audio Virtual Cable）是 VB-Audio 的捐赠软件（donationware）。用户在环境页点「安装」时，程序从 <https://vb-audio.com/Cable/> 指向的官方地址下载 `VBCABLE_Driver_Pack46.zip` 并启动其安装程序。**本程序不附带、不修改该驱动**，许可证与捐赠条款以 VB-Audio 为准。从本程序移除按键同传不会卸载该驱动。

完整依赖见 [`rust/Cargo.lock`](rust/Cargo.lock) 与 [`rust/ui/package-lock.json`](rust/ui/package-lock.json)。

## 语音识别运行库（`tools/sherpa-onnx`，随包发布，运行时加载，不静态链接）

| 组件 | 版本 | 许可证 |
|---|---|---|
| sherpa-onnx C API（`sherpa-onnx-c-api.dll`，k2-fsa/sherpa-onnx v2.0.4 的 Windows x64 shared MT 构建） | 2.0.4 | Apache-2.0 |
| ONNX Runtime（`onnxruntime.dll`，随上述 sherpa-onnx 构建发布） | 随 sherpa-onnx 2.0.4 | MIT |

来源与校验见 `scripts/fetch-sherpa-onnx.sh`。sherpa-onnx v2.0.4 的 `LICENSE` 为 Apache-2.0；ONNX Runtime 仓库许可证为 MIT。Windows 这一构建使用静态 CRT，不附带 Visual C++ 运行库。主程序仍可能带上 MSYS2 UCRT64 的 `libstdc++-6.dll`、`libgcc_s_seh-1.dll`（GPL v3 + GCC Runtime Library Exception）和 `libwinpthread-1.dll`（MIT / BSD-3-Clause），视 Tauri 构建而定。

## Azure 语音 SDK 运行库（`tools/azure-speech`，随包发布，运行时加载，不静态链接）

| 组件 | 版本 | 许可证 |
|---|---|---|
| Azure AI Speech SDK 原生库 `Microsoft.CognitiveServices.Speech.core.dll`（NuGet 包 `Microsoft.CognitiveServices.Speech` 的 `runtimes/win-x64/native`，未修改） | 1.53.1 | Microsoft Software License Terms（Microsoft Cognitive Services Speech SDK），专有许可，允许按 REDIST 清单再分发 |

- 来源与校验：<https://www.nuget.org/packages/Microsoft.CognitiveServices.Speech/1.53.1>，`scripts/fetch-azure-speech.sh` 固定了包与 DLL 的 SHA-256。只带 core DLL：音频以 PCM 推流，不需要麦克风、编解码和关键词识别扩展。
- 许可证全文：[`licenses/Microsoft-CognitiveServices-Speech-LICENSE.txt`](licenses/Microsoft-CognitiveServices-Speech-LICENSE.txt)；可再分发清单：[`licenses/Microsoft-CognitiveServices-Speech-REDIST.txt`](licenses/Microsoft-CognitiveServices-Speech-REDIST.txt)，其中列有 `Microsoft.CognitiveServices.Speech.core.dll`。发布包的 `tools/azure-speech/` 也附带这两份文件（2026-12-16 核对）。
- 许可证第 2 节允许把 REDIST 清单里的目标代码随应用分发，条件是：(i) 应用为其增加重要的主要功能（这里是按键同传）；(ii) 要求分发者与最终用户同意至少同等保护该代码与 Microsoft 的条款；(iii) 就应用的分发与使用使 Microsoft 免责（仅基于未修改的可分发代码的索赔除外）。不得以暗示来自 Microsoft 或获其认可的方式使用 Microsoft 商标。**对外分发 KikuCaption 时，分发者须自行满足 (ii)、(iii)**：最终用户对该 DLL 的使用受上述 Microsoft 许可条款约束。
- 许可证第 5 节：SDK 可能收集使用数据并发送给 Microsoft（见 <https://aka.ms/privacy>）。语音内容只在使用 Azure 语音同传时发往用户自己配置的 Azure 资源。
- 该 DLL 由 MSVC 构建，依赖 Microsoft Visual C++ 2015–2022 x64 运行库（`VCRUNTIME140.dll`、`MSVCP140.dll`）。本程序不附带该运行库，缺少时会提示从 <https://aka.ms/vs/17/release/vc_redist.x64.exe> 安装。
- 该 DLL 只由 `KikuCaption.exe` 在运行时加载，与 GPL 的 FFmpeg 没有链接关系（FFmpeg 是独立进程），不会因此受 GPL 约束；见文末「FFmpeg 与分发义务」。

## 录屏用 FFmpeg（独立可执行文件）

| 组件 | 来源 | 许可证 |
|---|---|---|
| FFmpeg 8.1.4（精简静态构建，`scripts/build-ffmpeg-min.sh`） | https://ffmpeg.org/releases/ | **GPL**（静态链接 libx264） |
| libvpl（Intel Quick Sync 调度器，静态链接进 FFmpeg） | https://github.com/intel/libvpl | MIT |
| libx264（经 FFmpeg 调用） | — | **GPL v2+** |

版本、SHA 与来源见 [`docs/FFmpeg.md`](docs/FFmpeg.md)。二进制不提交 Git；由发布脚本从 `tools/ffmpeg` 打包或由用户配置路径。

## 语音识别模型（不随包发布，在「环境」页按需下载）

| 组件 | 许可证 | 核对来源 |
|---|---|---|
| Parakeet TDT-CTC 0.6B 日语 int8（`nvidia/parakeet-tdt_ctc-0.6b-ja`，k2-fsa 导出的 CTC 分支 `model.int8.onnx` + `tokens.txt`，Hugging Face `csukuangfj/sherpa-onnx-nemo-parakeet-tdt_ctc-0.6b-ja-35000-int8`；本地日语字幕，离线，默认） | CC-BY-4.0 | Hugging Face 模型卡 `license: cc-by-4.0` |
| Parakeet TDT 0.6B v3 int8（`nvidia/parakeet-tdt-0.6b-v3`，k2-fsa 导出的 `encoder/decoder/joiner.int8.onnx`、`tokens.txt`、`bpe.vocab`，Hugging Face `csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8`；本地英语字幕，离线，默认） | CC-BY-4.0 | Hugging Face 模型卡 `license: cc-by-4.0` |
| X-ASR zh-en 离线 Zipformer transducer（带标点）int8（`GilgameshWind/X-ASR-zh-en`，上海交通大学 / 上海创智学院等；k2-fsa 导出，Hugging Face `csukuangfj2/sherpa-onnx-x-asr-zipformer-transducer-zh-en-punct-int8-2026-06-03`；本地中文字幕，离线，默认） | Apache-2.0 | Hugging Face 模型卡 `license: apache-2.0`，github.com/Gilgamesh-J/X-ASR `LICENSE` |
| Nemotron 3.5 ASR streaming 0.6B 560 ms int8（`nvidia/nemotron-3.5-asr-streaming-0.6b`，k2-fsa 导出的 `encoder/decoder/joiner.int8.onnx`、`tokens.txt`，Hugging Face `csukuangfj2/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11`；本地日语字幕，流式） | OpenMDW-1.1 | Hugging Face 模型卡 `license_name: openmdw-1.1`（openmdw.ai/license/1-1） |
| Nemotron Speech Streaming EN 0.6B 560 ms int8（`nvidia/nemotron-speech-streaming-en-0.6b`，k2-fsa 导出的 `encoder/decoder/joiner.int8.onnx`、`tokens.txt`，Hugging Face `csukuangfj2/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25`；本地英语字幕，流式） | NVIDIA Open Model License | Hugging Face 模型卡 `license_name: nvidia-open-model-license` |
| X-ASR zh-en streaming 160 ms Zipformer transducer（带标点）int8（`GilgameshWind/X-ASR-zh-en`，上海交通大学 / 上海创智学院等；k2-fsa 导出，GitHub release `asr-models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05.tar.bz2`；本地中文字幕，流式） | Apache-2.0 | Hugging Face 模型卡 `license: apache-2.0`，github.com/Gilgamesh-J/X-ASR `LICENSE` |
| TinyASR 日语（`ja.tzf`，INT4 Zipformer transducer；`dkaraush/tinyasr` 从 Hugging Face `dkaraush/tinyasr` 导出；本地日语字幕，离线，轻量可选） | Apache-2.0 | Hugging Face 模型卡 `license: apache-2.0`，github.com/dkaraush/tinyasr `LICENSE` |
| TinyASR 英语 / 俄语 / 乌克兰语（`en-ru-uk.tzf`，INT4 Zipformer transducer；`dkaraush/tinyasr`，Hugging Face `dkaraush/tinyasr`；本地英语字幕，离线，轻量可选） | Apache-2.0 | 同上 |
| TinyASR 中文（`zh.tzf`，INT4 Zipformer transducer；`dkaraush/tinyasr`，Hugging Face `dkaraush/tinyasr`；本地中文字幕，离线，轻量可选） | Apache-2.0 | 同上 |
| TinyASR 训练数据：YODAS、YODAS2（español-108k、中文 cmn 等，Espnet） | CC BY 3.0 | Hugging Face `dkaraush/tinyasr` 模型卡 Training Data |
| Silero VAD（`silero_vad.onnx`） | MIT | github.com/snakers4/silero-vad `LICENSE` |
| 3D-Speaker CAM++（`3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx`） | Apache-2.0 | github.com/modelscope/3D-Speaker `LICENSE` |

下载后按固定的 SHA-256 与文件大小校验（见 [`docs/UserGuide.md`](docs/UserGuide.md)）。每种本地识别语言只需要下载自己选用的那一个模型（离线、流式、TinyASR 轻量三选一）。Parakeet 权重（日语、英语）使用须遵守 CC-BY-4.0：保留署名 “NVIDIA, Parakeet”，注明许可并标明是否修改。Nemotron 3.5 ASR 按 OpenMDW-1.1 使用；Nemotron Speech Streaming EN 按 NVIDIA Open Model License 使用，再分发时附带该许可并保留声明 “Licensed by NVIDIA Corporation under the NVIDIA Open Model License”。int8 量化与 ONNX 导出由 k2-fsa 完成，KikuCaption 未改动权重。X-ASR（离线与流式）按 Apache-2.0 使用，再分发时附带 Apache-2.0 许可文本与原有声明。TinyASR（INT4 Zipformer，`dkaraush/tinyasr`）按 Apache-2.0 使用；再分发时附带 Apache-2.0 许可文本，并在说明中注明训练数据 YODAS / YODAS2 按 CC BY 3.0 许可（Espnet，含 `cmn`、`ja`、`es-108k` 等分片），保留对数据集作者的署名。

## 本地语音合成模型（不随包发布，在「模型市场」按需下载）

| 组件 | 许可证 | 核对来源 |
|---|---|---|
| Supertonic 3 int8（`Supertone/supertonic-3`；k2-fsa 导出，Hugging Face `csukuangfj2/sherpa-onnx-supertonic-3-tts-int8-2026-05-11` 提交 `cca5a0e6c96e1d2c720986bf7e75fcc81dee3ae4`：`duration_predictor.int8.onnx`、`text_encoder.int8.onnx`、`vector_estimator.int8.onnx`、`vocoder.int8.onnx`、`tts.json`、`unicode_indexer.bin`、`voice.bin`；本机日语和英语语音合成） | BigScience Open RAIL-M | 官方权重许可证全文见 [`licenses/OpenRAIL-M-Supertonic-3.txt`](licenses/OpenRAIL-M-Supertonic-3.txt)。sherpa 导出仓库里的 `LICENSE` 写成 MIT，与官方权重许可证不一致，本程序按 OpenRAIL-M 处理 |

下载前须在程序里阅读并确认 OpenRAIL-M 全文。Attachment A 的使用限制（含须标明内容为机器生成）适用于本模型的输出；界面把该输出标为「合成语音」。KikuCaption 未改动权重。下载后按固定的 SHA-256 与文件大小校验。本模型不能读中文。

## 本地翻译模型（不随包发布，在「设置 → API 设置」按需下载）

| 组件 | 许可证 | 核对来源 |
|---|---|---|
| M2M100-418M（`facebook/m2m100_418M`，MIT；ONNX 导出与 int8 / 量化文件来自 Hugging Face `Xenova/m2m100_418M` 提交 `9c374f0b7aca709787cea97b047bfbbd1559d177`：`onnx/encoder_model_int8.onnx`、`onnx/decoder_model_merged_quantized.onnx`、`tokenizer.json`；本地字幕翻译） | MIT | Hugging Face 模型卡 `facebook/m2m100_418M` `license: mit`；Xenova 导出页 |
| Firefox 翻译模型 2.x（`mozilla/translations` 的 Bergamot intgemm 模型，7 组语言对：ja→en、zh→en、en→zh、en→ja、fr→en、de→en、ko→en，共 23 个文件、339,385,747 字节；文件来自 Mozilla Remote Settings 的 `firefox-settings-attachments.cdn.mozilla.net` 固定附件地址，每个文件的 URL、大小和 SHA-256 都写死在 `kiku-components/src/catalog.rs`） | MPL-2.0 | `mozilla/translations` README："The model files are distributed under the MPL 2.0 license"（<https://github.com/mozilla/translations>）；Remote Settings 列表 <https://firefox.settings.services.mozilla.com/v1/buckets/main/collections/translations-models/records> |

KikuCaption 未改动权重。下载后按固定的 SHA-256 与文件大小校验。Firefox 模型的附件地址是 GUID 文件名、不是内容哈希；Mozilla 标注 `cache-control: immutable`，若内容被替换，校验会失败而不会装进错误文件。

## FFmpeg 与分发义务（务必阅读）

- 本项目随附/使用的 **FFmpeg 为 GPL v3 构建**（含 libx264）。**个人本机使用**通常不产生对外分发义务。
- **对外分发**（把包含该 FFmpeg 构建的发布包给他人）时，你必须履行 **GPL v3** 义务：随附相应源码或书面提供源码的
  offer、保留版权与许可证声明、以相同许可证条款分发相应部分。
- **不得**声称 KikuCaption「整体」以与 GPL 冲突的许可证发布：一旦捆绑 GPL 的 FFmpeg 并对外分发，该组合分发受
  GPL 约束。若需避免 GPL，请改用 LGPL 构建的 FFmpeg 或不捆绑 FFmpeg（由用户自备）。
- 如仅分发应用本体、而 FFmpeg 由用户自行获取，则应用部分按其 MIT/Apache 许可证分发，FFmpeg 的义务由
  用户获取时承担。

各许可证全文与获取方式见 [`licenses/`](licenses/README.md)。
