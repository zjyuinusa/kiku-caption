# KikuCaption 双语字幕（浏览器插件）

在网页视频上显示双语字幕，Chrome 与 Edge（Manifest V3，Chrome ≥ 116）。

- **YouTube 有字幕的视频**：直接读取播放器自己请求的字幕（含自动生成字幕），翻译用
  YouTube 自带的机器翻译（免费，不需要 KikuCaption），或交给本机 KikuCaption 用你在应用里配置的翻译服务商和词典翻译（批量、带上下文）。
- **没有字幕的视频 / 任何网站**：点「识别此标签页的音频」，插件捕获标签页声音（你仍然能听到），转成 16 kHz 单声道送给本机 KikuCaption，
  按应用里的识别设置（本地模型或 API）出字幕并翻译，实时显示（灰色是正在识别的句子）。

插件只连接 `ws://127.0.0.1:<端口>`，不会把任何 API Key 存在插件里或经过插件。协议与安全模型见
[`../docs/BrowserExtension.md`](../docs/BrowserExtension.md)。

## 构建

```bash
npm ci
npm test         # 单元测试（json3/XML 字幕解析、ASR 片段合并、对齐、重采样、调度、连接客户端）
npm run build    # 类型检查 + esbuild 打包到 dist/
```

需要 Node 22.18+ / 24（测试直接运行 TypeScript）。

## 安装（加载已解压的扩展）

1. `npm run build`。
2. Chrome 打开 `chrome://extensions`（Edge：`edge://extensions`），打开右上角「开发者模式」。
3. 点「加载已解压的扩展程序」，选择 `browser-extension/dist` 文件夹。
4. 扩展 ID 应为 `hkecogglihmaongcojejjckbpjaembog`（`manifest.json` 里的 `key` 固定了它；KikuCaption 默认只允许这个 ID）。

## 与 KikuCaption 配对

1. KikuCaption →「设置 → 浏览器插件」→ 打开「允许浏览器插件连接」（默认关闭）。
2. 复制那里显示的**配对码**。
3. 点浏览器工具栏里的插件图标 →「配对」→ 粘贴配对码，端口保持与应用一致（默认 47631）→「保存并连接」。
4. 状态显示「已连接」即可。在应用里「重新生成」配对码会立刻断开所有插件，需要重新粘贴。

只用 YouTube 字幕 + YouTube 免费翻译时不需要配对。

## 使用

- 打开 YouTube 视频：有字幕的视频自动显示双语字幕（播放器没开字幕时插件会替你打开一个轨道）。
  插件显示字幕期间会隐藏 YouTube 自己的字幕，避免重叠。
- 弹出窗口里可以选择：字幕来源、标签页识别语言、翻译目标语言、网站字幕的翻译引擎、显示原文/译文、字号。
- 字幕可以用鼠标拖动；全屏时也会显示。
- 快捷键：`Alt+Shift+K` 显示/隐藏字幕，`Alt+Shift+L` 开始/停止识别当前标签页（`chrome://extensions/shortcuts` 可改）。
- 标签页识别必须由你点击插件图标或按快捷键启动（浏览器的 tabCapture 限制）。

## 文件

| 路径 | 作用 |
|---|---|
| `src/background.ts` | Service worker：到 KikuCaption 的控制连接（翻译）、离屏文档、标签页识别的开始/停止、快捷键 |
| `src/offscreen.ts` + `src/worklet.ts` | 离屏文档：捕获标签页音频、保持可听、AudioWorklet → 重采样 → 100 ms PCM 帧 → WebSocket |
| `src/content/yt-main.ts` | YouTube 页面主世界脚本：拦截播放器的 `/api/timedtext` 请求，转发字幕正文；替内容脚本用同样的令牌请求翻译轨 |
| `src/content/youtube.ts` | YouTube 字幕：轨道选择、ASR 片段合并、YouTube 翻译 / KikuCaption 翻译调度、换视频（SPA） |
| `src/content/overlay.ts` | 字幕层（Shadow DOM）：对齐 `video.currentTime`、广告时隐藏、拖动、全屏、实时字幕模式 |
| `src/popup.ts` | 弹出窗口 |
| `src/lib/*` | 纯逻辑（有单元测试）：字幕解析与对齐、重采样、timedtext URL、翻译调度、协议客户端、设置 |

YouTube 相关的 URL 与页面细节只在 `lib/timedtext.ts`、`content/yt-main.ts`、`content/youtube.ts` 三个文件里；YouTube 改版时只需改这里。
读不到字幕时，弹出窗口仍可用标签页音频识别。

## 手动测试清单（需要真实浏览器）

1. 加载扩展，确认 ID 为 `hkecogglihmaongcojejjckbpjaembog`；未开启 KikuCaption 连接时弹出窗口显示「无法连接」。
2. 在应用里开启连接，粘贴配对码 → 「已连接」；故意输错 → 「配对码不正确」；重新生成配对码 → 插件变成未连接。
3. YouTube 有人工字幕的视频（如英文字幕）→ 双语显示，原文与画面同步；拖动进度条、改播放速度后仍同步。
4. 只有自动生成字幕的视频 → 原文按句子合并显示，YouTube 翻译可用时显示译文。
5. 翻译引擎切到 KikuCaption（应用里已配置翻译服务商）→ 译文陆续出现；未配置时选项不可用。
6. 页内跳到另一个视频（不刷新页面）→ 字幕切换到新视频，不残留旧字幕。
7. 广告播放时字幕层隐藏，广告结束后恢复。
8. 全屏（按 `f`）→ 字幕仍显示；`Alt+Shift+K` 切换显示。
9. 没有字幕的视频 / B 站 / 其他网站 → 点「识别此标签页的音频」：声音仍能听到，几秒后出现灰色实时字幕，句子结束后变成正式字幕并带译文；再点停止。
10. 识别中在应用里开始会议 → 插件识别停止并提示「KikuCaption 开始了会议」；会议中点识别 → 提示正在开会。
11. 两个标签页先后启动识别 → 第二个提示另一个标签页正在识别。
12. 关闭正在识别的标签页 → 识别自动停止（应用「设置 → 浏览器插件」状态里音频会话消失）。
