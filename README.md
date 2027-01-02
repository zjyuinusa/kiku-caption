# KikuCaption

简体中文 | [English](README.en.md)

KikuCaption 是一款面向 Windows 11 的本地会议录制与实时字幕工具，主要用于 Microsoft Teams、线上培训、技术说明会和本地媒体回放。

它可以同时录制屏幕、系统声音和麦克风。实时字幕有两种方式：本机模型（默认，音频不离开这台电脑），或把语音片段发给公司提供的多模态 LLM API。翻译同样可以选云端 OpenAI 兼容 API 或本机模型；会议要点走 OpenAI 兼容 API。

> 程序使用 Rust（Tauri 2 + Svelte）实现，源码位于 `rust/`，主程序约 19 MB、发布包 zip 约 21 MB。
> 旧版本留下的设置、API Key、词典、会议数据库与会议文件可直接沿用。开发说明见 [`docs/Rust.md`](docs/Rust.md)。

## 主要功能

- 录制整个屏幕或指定窗口，保存为 MP4。
- 同时采集系统声音和麦克风；自己的发言也可进入录音与实时字幕。
- 本地识别支持 17 种语言（中、英、日、韩、粤、法、德、西、俄等），模型在「模型市场」里下载、更新、选用和卸载：标准（离线，日语默认 Parakeet CTC、英语 Parakeet v3、中文 X-ASR）、低延迟（流式，Nemotron / X-ASR 流式）、轻量（TinyASR，约 35–45 MB，低端机也能跑），以及多语言的 SenseVoice 和 Whisper。
- API 模式先在本机切分语音，再把每一段发给已配置的多模态模型。程序不会自己在本地和云端之间切换。
- 显示渐进式字幕、置顶字幕浮窗和从第一条到最后一条的完整会议时间线。
- 将最终字幕实时保存到 SQLite，并导出 JSON、TXT 和 SRT；程序异常退出后可恢复。
- 可选把最终字幕翻译成当前界面语言：云端 OpenAI 兼容 API，或本机的 M2M100（约 636 MB，语言多）/ Firefox 翻译（约 324 MB，速度快、内存少，译成中 / 英 / 日）。日中互译弱于云端 API。与界面语言相同的句子不翻译。
- 支持专业术语词典，为不同识别语言保存和切换 Initial Prompt 与 Hotwords。
- 可为每条字幕标上说话人（S1、S2…）。声纹只在内存里计算，不保存、不上传。
- 可根据最终原文字幕生成会议要点 Markdown。本地模式不发送录音或视频；API 模式只发送切好的语音片段。
- 内置会议回放，点击字幕可跳转到对应时间，并可调整字幕时间偏移。
- 支持字幕搜索、历史会议浏览及删除整个会议记录。
- 最小化到系统托盘，可从托盘开始/停止会议、显示浮窗、开关鼠标穿透或打开主窗口。
- 按键同传：按住快捷键，把自己的话译成对方的语言并读出来。可用云端语音、Windows 系统语音或本机 Supertonic 3（日语、英语），见 [`docs/PushToTalk.md`](docs/PushToTalk.md)。
- 录屏中断或没有画面时立即提醒，字幕不受影响。
- 界面支持 15 种语言：简体中文、English、日本語、한국어、Español、Français、Deutsch、Português、Italiano、Русский、हिन्दी、Bahasa Indonesia、Tiếng Việt、ไทย、Türkçe。

## 运行环境

- Windows 11 x64
- 建议 16 GB 内存
- 使用系统自带的 Microsoft Edge WebView2 Runtime（Windows 11 已内置），无需另装运行时
- 不需要安装 Python。sherpa-onnx 运行库在 `tools\sherpa-onnx`（`sherpa-onnx-c-api.dll` 与 `onnxruntime.dll`，约 22 MB）
- 无独立显卡也可以运行；识别使用 CPU
- 本地模型：在「模型市场」下载和选用。TinyASR 约 35–45 MB，其他约 170–680 MB，日语默认 Parakeet CTC 约 625 MB。标「推荐」的适合这台电脑，但不会自动切换
- API 模式另需 Silero VAD（约 0.6 MB）。说话人标签另需 3D-Speaker CAM++（约 27 MB）。这两项在模型市场的「其他」里下载

本地模型在开始识别时加载，加载后会多占用内存；退出会议后释放。没有单独的后台预热开关。

## 安装发布版

1. 将 `KikuCaption-<版本>-full-rust-x86_64-pc-windows-gnu.zip` 解压到桌面、文档等当前用户可写目录
   （`KikuCaption.exe` 旁必须有 `WebView2Loader.dll`）。
2. 启动 `KikuCaption.exe`，等待自动环境检查完成。
3. 打开“模型市场”，下载所选识别语言的本地模型（本地字幕必需）。若使用 API 模式，再下载 Silero VAD；若要说话人标签，再下载声纹模型。下载后会校验 SHA-256。

FFmpeg 随正式发布包放在 `tools\ffmpeg`；若使用自行构建的包，则需要在设置中指定 FFmpeg。

## 模型目录

默认模型目录为：

```text
models\sherpa\
├─ parakeet-tdt_ctc-0.6b-ja-int8\model.int8.onnx                 （日语离线，默认）
├─ parakeet-tdt_ctc-0.6b-ja-int8\tokens.txt
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\encoder.int8.onnx  （日语流式）
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\decoder.int8.onnx
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\joiner.int8.onnx
├─ nemotron-3.5-asr-streaming-0.6b-560ms-int8\tokens.txt
├─ silero_vad.onnx
└─ speaker\3dspeaker_speech_campplus_sv_zh-cn_16k-common.onnx
```

本地日语模式需要选中的模型的文件：离线 Parakeet 是 `model.int8.onnx` 与 `tokens.txt`，流式 Nemotron 是 `encoder/decoder/joiner.int8.onnx` 与 `tokens.txt`，TinyASR 是 `tinyasr-ja\ja.tzf` 单文件（英语 `parakeet-tdt-0.6b-v3-int8\`、`nemotron-speech-streaming-en-0.6b-560ms-int8\`、`tinyasr-en-ru-uk\en-ru-uk.tzf`，中文 `x-asr-zh-en-punct-int8\`、`x-asr-160ms-streaming-zh-en-punct-int8\`、`tinyasr-zh\zh.tzf`）。`.tzf` 模型以 `.tzf.gz` 下载并在本地按 SHA-256 校验后解压。旧版本下载的模型目录不变，可以直接用。新版本换了某个模型的文件时，模型市场里已安装的它显示「有更新」，点「更新」下载并校验通过后才替换旧文件。API 模式需要 `silero_vad.onnx`。说话人标签需要 CAM++ 模型；缺少时字幕仍可用，只是没有 S1、S2。

无法访问下载源时，可在 `appsettings.json` 的 `ModelDownload:BaseUrl` 指向内部镜像（文件仍需通过固定的 SHA-256 校验），或按 [`docs/UserGuide.md`](docs/UserGuide.md) 列出的文件名手动放入上述目录。运行库不在这个目录，而在 `tools\sherpa-onnx`。

## 第一次使用

1. 打开右上角的环境状态，确认以下关键项目正常：
   - sherpa-onnx 运行库
   - 当前字幕模式需要的模型（本地模式要所选语言的模型；API 模式要 Silero VAD 和语音识别 API）
   - 音频输出设备
   - FFmpeg
   - 输出目录和可用磁盘空间
2. 在“设置 → 常用”选择界面语言、默认识别语言、字幕模式和会议输出目录。需要说话人标签时保持“显示说话人”打开。
3. 在“设置 → 字幕”调整浮窗字号、字体、透明度和行数。
4. 如需提高专业术语命中率，在“词典”复制内置词典，加入业务术语并设为当前词典。
5. 如需云端翻译或会议要点，在“设置 → API 设置”添加服务商（地址、认证方式、API Key），为翻译和会议要点选择模型，然后测试。只用本机翻译时，在同一页把翻译引擎改成“本地模型”。
6. 如使用 API 字幕模式，在同一页为语音识别选择服务商和模型，然后测试。

## 录制会议

1. 在首页选择识别语言。
2. 按需启用翻译。来源语言跟随识别语言，目标语言是界面语言。
3. 点击“开始会议”。
4. 选择录制整个屏幕或指定窗口，并选择是否采集系统声音和麦克风。
5. 开始后，右侧显示完整会议字幕；字幕浮窗可以独立显示、置顶或鼠标穿透。
6. 点击“停止”安全结束录屏、完成字幕写入并导出文件。

会议运行时可最小化到任务栏通知区域，识别、录制、翻译和字幕保存不会停止。

## 历史、搜索与回放

- 首页左侧显示历史会议，选择后可加载其完整字幕。
- 点击“回放”在回放窗口中打开 MP4；点击字幕可跳到对应时间，可调整播放速度。
- 使用“搜索”查找原文或译文，并跳转到相应字幕和回放位置。
- 若字幕与视频存在固定偏移，可在回放窗口调整字幕时间偏移。
- 删除会议前会显示确认框；确认后会删除数据库记录以及该会议的整个输出文件夹，此操作不可撤销。

## 翻译与会议要点

翻译功能只发送最终确认的原文字幕，不发送音频、视频或 partial 字幕。目标语言是界面语言；与这一句的语言相同时不翻译。取消首页的翻译勾选后，后续字幕将停止创建新的翻译任务。

会议停止后或打开历史会议时，可以生成会议要点：

- 讲座：整理内容概要、主要主题、关键知识点、流程、结论和注意事项。
- 多人讨论：整理会议概述、讨论主题、主要观点、决定事项、待办事项、未解决问题和风险。
- 若字幕带有 S1、S2 这类标签，要点可以用来区分发言；标签来自本机声纹聚类，不是真实姓名，也不会推断主持人等角色。
- 输入仅使用最终原文字幕，不包含翻译文本、录音或视频。
- 结果以 `minutes.json`（状态）和 `meeting-minutes.md`（阅读用）保存到对应会议目录。

API Key 使用 Windows DPAPI 按当前用户加密保存，不写入 `appsettings.json`、SQLite、会议文件或日志。

## 会议输出

每场会议使用独立目录，通常包含：

```text
Meetings\<日期时间_会话ID>\
├─ meeting.mp4
├─ transcript.json
├─ transcript.txt
├─ transcript.srt
├─ translation.srt
├─ minutes.json / meeting-minutes.md          # 生成会议纪要后
└─ session.json
```

数据库默认位于输出根目录的 `kikucaption.db`。会议文件属于用户数据，不会因为卸载应用而自动删除。

## 常见问题

### 程序无法启动

确认 `KikuCaption.exe` 与 `WebView2Loader.dll` 在同一目录。若上次异常退出后无法再次启动，在任务管理器中结束残留的
`msedgewebview2.exe`（命令行含 `com.kikucaption.app`）后重试；极少数精简系统需要安装 Microsoft Edge WebView2 Runtime。

### 环境检查提示 sherpa-onnx 运行库缺失

`tools\sherpa-onnx` 里需要 `sherpa-onnx-c-api.dll` 和 `onnxruntime.dll`。请重新解压完整的发布包，或在源码目录运行 `scripts/fetch-sherpa-onnx.sh`。

### 首次开始识别较慢

本地模式要先加载识别模型（大约数秒）。加载完成后，实时识别远快于播放速度。

### 翻译或会议要点失败

先在“设置 → API 设置”里点“测试”。检查 Endpoint、Model/Deployment、API Version、认证模式和 API Key。HTTP 200 但仍失败通常代表公司 API 返回内容不符合预期 JSON 格式。

### 录屏不可用但字幕正常

检查 FFmpeg 和录制目标。录屏模块故障会与字幕隔离，原文字幕仍会继续保存。

## 隐私说明

- 本地字幕模式和专业术语词典均在本机运行；只有点击“下载”时才会联网下载模型。声纹只在内存中计算。
- API 字幕模式会把切好的语音片段发给语音识别 API。云端翻译和会议要点只发送最终文字，不发送录音；本地翻译不联网。
- 普通日志不记录完整字幕、翻译正文、原始 PCM 或 API Key。
- 请遵守所在公司的会议录制、转录和数据处理政策。

## 从源码构建

需要 Windows 11、Node.js 和 MSYS2 UCRT64（`mingw-w64-ucrt-x86_64-rust`、`gcc`、`cmake`、`ninja`、`clang`）。Cargo 通过
`scripts/cargo-ucrt.sh` 调用，可在 Git Bash 或 PowerShell 中运行：

```bash
cd rust/ui && npm install && npm run build && cd ../..
scripts/fetch-sherpa-onnx.sh                            # tools/sherpa-onnx（不参与编译）
scripts/cargo-ucrt.sh build --release -p kiku-app       # KikuCaption.exe
scripts/cargo-ucrt.sh build --release -p kiku-cli       # kiku-cli.exe
scripts/cargo-ucrt.sh test --workspace
```

精简版 FFmpeg 在 MSYS2 UCRT64 终端中单独构建：

```bash
./scripts/build-ffmpeg-min.sh    # 输出到 tools/ffmpeg
```

生成发布包：

```powershell
.\scripts\publish-rust.ps1          # 发布目录、zip 与 SHA-256
```

发布目录和 ZIP 会包含 `tools\sherpa-onnx` 与 `tools\ffmpeg`，但不会包含模型、会议数据、日志或密钥。
测试方法、目录结构与 `kiku-cli` 用法见 [`docs/Rust.md`](docs/Rust.md)。

## 文档

- [`docs/UserGuide.md`](docs/UserGuide.md)：详细用户操作说明
- [`docs/Rust.md`](docs/Rust.md)：程序结构（Tauri 2 + Svelte）、构建、测试与发布
- [`docs/Delivery.md`](docs/Delivery.md)：发布与交付说明
- [`docs/Storage.md`](docs/Storage.md)、[`docs/Recording.md`](docs/Recording.md)、[`docs/Translation.md`](docs/Translation.md)、[`docs/Recovery.md`](docs/Recovery.md)、[`docs/FFmpeg.md`](docs/FFmpeg.md)、[`docs/Security.md`](docs/Security.md)：各模块说明
- [`docs/Verification.md`](docs/Verification.md)：测试和人工验证记录
- [`PROJECT.md`](PROJECT.md)：项目启动阶段的原始需求和里程碑基线，并非当前成品功能清单

## 许可证与第三方组件

第三方依赖及分发义务见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。随包 FFmpeg 为 GPL 构建；对外分发时请遵守相应许可证要求。

KikuCaption — Designed & built by Yu. Contributor: Claude.
