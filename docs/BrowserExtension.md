# 浏览器插件连接（kiku-bridge）

浏览器插件（`browser-extension/`）在网页视频上显示双语字幕。它需要识别或用应用的翻译服务商翻译时，
连接本机运行的 KikuCaption。连接由 `rust/crates/kiku-bridge` 提供，桌面版（`kiku-app/src/bridge.rs`）和
`kiku-cli serve` 共用同一份代码。

## 开关与端口

- 「设置 → 浏览器插件」→「允许浏览器插件连接」，**默认关闭**（`settings.json` 的 `BrowserBridgeEnabled`）。
- 只监听 **`127.0.0.1`**，固定端口，默认 **47631**（`BrowserBridgePort`，小于 1024 时恢复默认）。
- 允许的扩展 ID（`BrowserBridgeExtensionIds`），默认只有本仓库插件的固定 ID `hkecogglihmaongcojejjckbpjaembog`
  （插件 `manifest.json` 的 `key` 决定这个 ID，任何电脑上「加载已解压」都一样）。
- 配对码：20 位 Crockford Base32（`XXXX-XXXX-XXXX-XXXX-XXXX`，约 100 bit），第一次需要时生成，
  用 DPAPI（当前用户，独立 entropy）加密保存在 `%LOCALAPPDATA%\KikuCaption\secrets\bridge.token`。
  「重新生成」立即断开所有插件连接。改端口、改允许的 ID、关闭开关都会重启服务并断开现有连接。

## 安全模型

任何网页都能尝试连接 `localhost`，所以每一层都拒绝：

1. **握手（HTTP Upgrade）**：`Host` 必须是 `127.0.0.1:<端口>` 或 `localhost:<端口>`（防 DNS rebinding）；
   `Origin` 必须是 `chrome-extension://<允许的 ID>`。网页（`https://…`）、没有 Origin 的客户端都得到 HTTP 403，
   连 WebSocket 都建立不了。
2. **配对码**：连接后 5 秒内第一条消息必须是 `hello`，带正确的配对码（常数时间比较；`O/I/L` 按 `0/1/1` 容错，忽略 `-` 与大小写）。
   错误 → `error{code:"unauthorized"}` 并关闭（4401）。60 秒内错 10 次后，所有新连接拒绝到窗口结束。
3. **限制**：最多 4 个连接；文本消息 ≤ 64 KiB、二进制帧 ≤ 64 KiB（超出关闭 4413）；每连接每秒 ≤ 200 条消息；
   翻译每分钟 ≤ 60 次、同时 ≤ 2 个，每次 ≤ 64 条、每条 ≤ 1000 字、上下文 ≤ 8 行；
   音频按 16 kHz 的 1.5 倍限速（允许 10 秒突发），超出的帧丢弃并告警。语言代码只接受短的字母/连字符代码。
4. **不出密钥**：`welcome` 只说模式（local/api）、可用语言、能否识别、能否翻译。API Key、Base URL、服务商名称、
   模型都不会发给插件；翻译走应用已有的 `Translator`（`ChatClient`），密钥在应用内按请求从 DPAPI 读取。
5. **不留痕**：插件的字幕不入库、不写会话文件；日志只记录连接/拒绝的原因和计数，不记录字幕文本和配对码。

## 与会议的关系

- 同一时间**只有一个**插件音频会话（任何连接）；第二个得到 `audio_busy`。
- **会议优先**：会议进行中拒绝新的插件音频会话（`audio_unavailable`）；开始会议时正在进行的插件会话被停止
  （`audio_stopped{reason:"meeting_started"}`）。识别引擎、模型内存和 CPU 不与会议争抢，会议记录也不会混入网页声音。
- 网站字幕的翻译（`translate`）任何时候都可以用，包括会议中（只占翻译服务商的请求额度）。
- 插件会话使用应用当前的识别设置（本地模型或 API），不分说话人、不带会前资料的术语。

## 协议（版本 1）

WebSocket `ws://127.0.0.1:<端口>/`。文本帧是 JSON（`type` 字段区分），二进制帧是音频：
**16 kHz、单声道、s16le**，长度为偶数，建议 100 ms（3200 字节）一帧，只在 `audio_started` 之后发送。

### 客户端 → 服务端

| type | 字段 | 说明 |
|---|---|---|
| `hello` | `protocol`（=1）、`token`、`client`（可选） | 必须是第一条 |
| `start_audio` | `language`（`ja`/`en`/`zh`/`auto`）、`target_language`（可选）、`translate` | 开始音频会话 |
| `stop_audio` | | 停止；服务端送完剩余结果后回 `audio_stopped{reason:"stopped"}` |
| `translate` | `req_id`、`source_language`、`target_language`、`cues:[{id,text}]`、`context:[…]` | 翻译一批相邻字幕 |
| `ping` | `t`（可选） | 回 `pong` |
| `status` | | 回 `status` |

### 服务端 → 客户端

| type | 字段 |
|---|---|
| `welcome` | `protocol`、`server`、`mode`（`local`/`api`）、`languages`、`audio{available,reason?}`、`translation` |
| `audio_started` | `language`、`mode` |
| `partial` | `text`、`stable`（正在识别的句子，可能被替换） |
| `final` | `seq`、`text`、`start`、`end`（秒，从会话开始）、`language`、`speaker?` |
| `translation` / `translation_failed` | `seq`（对应 `final`）、`text` / `code` |
| `segment_failed` | `start`、`end`、`code` |
| `audio_stopped` | `reason`：`stopped`、`meeting_started`、`ended`、`fault`、`disconnected`、`shutdown` … |
| `translated` | `req_id`、`cues:[{id,text?,error?}]` |
| `pong`、`status` | `status`：`audio_active`、`audio`、`translation`、`dropped_audio_seconds` |
| `error` | `code`、`message`、`req_id?` |

错误码：`unauthorized`、`protocol_version`、`bad_message`、`bad_language`、`too_many_cues`、`cue_too_long`、`too_large`、
`bad_audio`、`no_audio_session`、`audio_busy`、`audio_unavailable`、`audio_rate`、`translation_unavailable`、
`rate_limited`、`busy`、`engine_unavailable`、`unsupported_language`、`model_not_found`。
关闭码：4401 未授权、4400 协议错误、4413 消息过大、4429 限流、4403 配对码/允许列表已变更、4503 服务关闭。

### 批量翻译

`translate` 把一批字幕编号成 `[n] 文本` 一次交给翻译服务商（上下文行编号在前，结果里丢弃），每段 ≤ 1500 字；
返回的编号对不上时逐条重试（最多 8 条）。源语言与目标语言相同时原样返回。插件按播放位置调度：
当前字幕开始，往后 30 条、往前 2 条，每批 12 条，带前 3 行作上下文，同时最多 2 批。

## YouTube 字幕

- 主世界脚本（`content/yt-main.ts`）包装 `fetch` 与 `XMLHttpRequest`，只关心 `youtube.com/api/timedtext`：
  播放器请求字幕时（URL 里带 `pot` 等令牌），把正文转给内容脚本。插件**不自己拼**字幕 URL，因为缺令牌的请求会被拒绝。
- 播放器没开字幕时，插件按「识别语言 → 人工字幕 → 任意」选一个轨道，通过播放器 API 打开（这可能会被 YouTube 记住为字幕偏好）。
- 免费翻译：把播放器的同一个 URL 加上 `tlang=<目标>`、`fmt=json3` 再请求一次，按时间对齐到原文。
- 自动生成（ASR）轨道是滚动的短片段：先按句末标点/停顿/长度合并成句子；YouTube 对 ASR 轨的翻译是逐片段的，质量一般。
- 局限与风险：YouTube 随时可能改 URL 参数、令牌或播放器 API；部分视频/语言没有 `tlang` 翻译（插件提示并改用 KikuCaption 翻译，
  若已配对）；读不到字幕时弹出窗口仍可用标签页音频识别。YouTube 相关代码只在 `lib/timedtext.ts`、`content/yt-main.ts`、`content/youtube.ts`。

## 标签页音频

`chrome.tabCapture.getMediaStreamId` 必须在用户点击插件图标或按快捷键时调用；离屏文档用这个 ID 拿到音频流，
接回扬声器（否则网页会变哑），AudioWorklet 取单声道，流式 Blackman 窗 sinc 重采样到 16 kHz（低通 0.9×奈奎斯特，
防止 48 kHz 的高频混叠），转 s16 后按 100 ms 一帧发送。识别语言 `auto` 只在 API 模式可用；本地模式需要对应语言的本地模型。

## kiku-cli serve（无界面）

```bash
# 只用本地模型；配对码每次启动随机生成并打印，也可以用环境变量固定
KIKU_BRIDGE_TOKEN=ABCD-EFGH-JKMN-PQRS-TVWX kiku-cli --runtime-dir tools/sherpa-onnx --model-dir models/sherpa serve --port 47631
kiku-cli --use-app-settings serve                       # 翻译用桌面版的翻译服务商与 DPAPI 密钥
kiku-cli serve --allow-extension <另一个扩展 ID> --for 300   # 再允许一个 ID；300 秒后退出
```

测试客户端（不需要浏览器，按真实时间推流一个 16 kHz 单声道 WAV，打印 JSON 行和延迟统计）：

```bash
KIKU_BRIDGE_TOKEN=... cargo run -p kiku-bridge --example stream_wav -- clip.wav --port 47631 --language ja --seconds 60
```

## 测试

- `kiku-bridge` 单元测试：协议解析与限制、配对码生成/比较/容错、Origin 与 Host、限流、批量翻译编号与回退。
- `kiku-bridge/tests/server.rs`：真实 TCP 上的 WebSocket——网页 Origin / 错误 Host 被拒、错误配对码与锁定、hello 超时、
  `welcome` 不含密钥、用假 VAD + 假识别器 + 假翻译推流 WAV 得到 final 与译文、翻译批次与限流、帧错误与超大帧、
  音频限速、单会话与会议优先、配对码变更断开、连接数上限、只绑定回环地址。
- 插件：`npm test`（字幕解析、ASR 合并、对齐、重采样精度与抗混叠、调度、协议客户端）。
