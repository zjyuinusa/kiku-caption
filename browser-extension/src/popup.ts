// Popup: connection and pairing, caption source, languages, translation engine, overlay options,
// and the tab-audio button (opening the popup is the user gesture tabCapture needs).

import { loadSettings, saveSettings, tabStreamId, type Settings, type StatusReply } from "./lib/settings.ts";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

const CONNECTION_TEXT: Record<string, string> = {
  connected: "已连接",
  unpaired: "尚未配对：粘贴 KikuCaption 显示的配对码",
  unauthorized: "配对码不正确",
  unreachable: "无法连接：请在 KikuCaption「设置 → 浏览器插件」中启用连接，并确认端口一致",
  closed: "连接已断开",
};

const ERROR_TEXT: Record<string, string> = {
  audio_unavailable: "KikuCaption 正在开会，暂时不能识别标签页音频",
  audio_busy: "另一个标签页正在识别",
  engine_unavailable: "KikuCaption 无法启动识别（检查模型是否已下载）",
  no_token: "请先配对",
  unreachable: "无法连接 KikuCaption",
  unauthorized: "配对码不正确",
  translation_unavailable: "KikuCaption 没有配置翻译服务商",
  meeting_started: "KikuCaption 开始了会议，识别已停止",
  capture_failed: "无法捕获此标签页的音频",
  unsupported_language: "KikuCaption 没有这个语言的本地模型",
  model_not_found: "KikuCaption 找不到识别模型（先在应用里下载）",
  rate_limited: "请求太频繁，稍后再试",
};

let status: StatusReply | null = null;

function describe(s: StatusReply): string {
  if (s.connection !== "connected") return CONNECTION_TEXT[s.connection] ?? `无法连接（${s.connection}）`;
  const mode = s.mode === "api" ? "云端 API 模式" : "本地模式";
  const tr = s.translation ? "可翻译" : "未配置翻译";
  return `已连接 ${s.server ?? "KikuCaption"} · ${mode} · ${tr}`;
}

function render(s: StatusReply) {
  status = s;
  const dot = $("dot");
  dot.className = `dot ${s.connection === "connected" ? "ok" : s.connection === "unpaired" ? "" : "bad"}`;
  $("status").textContent = describe(s);
  const ta = s.tabAudio;
  const busy = ta.state === "running" || ta.state === "starting";
  $<HTMLButtonElement>("tab-audio").textContent = busy ? "停止识别标签页音频" : "识别此标签页的音频";
  $<HTMLButtonElement>("tab-audio").classList.toggle("stop", busy);
  const note = ta.state === "error" ? ERROR_TEXT[ta.error ?? ""] ?? ta.error ?? "" : ta.state === "starting" ? "正在启动…（首次加载模型需要几秒）" : ta.state === "running" ? `识别中（${ta.language ?? ""}）` : "";
  $("tab-note").textContent = note;
  if (s.connection === "connected" && s.audio && !s.audio.available && !busy) $("tab-note").textContent = ERROR_TEXT.audio_unavailable;
  const kiku = $<HTMLOptionElement>("engine-kiku");
  kiku.disabled = s.connection === "connected" && s.translation === false;
}

async function refresh(reconnect = false) {
  render(await chrome.runtime.sendMessage({ type: "status", reconnect }));
}

function bind<K extends keyof Settings>(id: string, key: K, parse: (el: HTMLInputElement | HTMLSelectElement) => Settings[K]) {
  const el = $<HTMLInputElement | HTMLSelectElement>(id);
  el.addEventListener("change", () => void saveSettings({ [key]: parse(el) } as Partial<Settings>));
}

async function init() {
  const s = await loadSettings();
  $<HTMLInputElement>("token").value = s.token;
  $<HTMLInputElement>("port").value = String(s.port);
  $<HTMLSelectElement>("source").value = s.source;
  $<HTMLSelectElement>("language").value = s.recognitionLanguage;
  $<HTMLSelectElement>("target").value = s.targetLanguage;
  $<HTMLSelectElement>("engine").value = s.engine;
  $<HTMLInputElement>("overlay").checked = s.overlayEnabled;
  $<HTMLInputElement>("show-original").checked = s.showOriginal;
  $<HTMLInputElement>("show-translation").checked = s.showTranslation;
  $<HTMLInputElement>("font-size").value = String(s.fontSize);

  bind("source", "source", (el) => el.value as Settings["source"]);
  bind("language", "recognitionLanguage", (el) => el.value);
  bind("target", "targetLanguage", (el) => el.value);
  bind("engine", "engine", (el) => el.value as Settings["engine"]);
  bind("overlay", "overlayEnabled", (el) => (el as HTMLInputElement).checked);
  bind("show-original", "showOriginal", (el) => (el as HTMLInputElement).checked);
  bind("show-translation", "showTranslation", (el) => (el as HTMLInputElement).checked);
  bind("font-size", "fontSize", (el) => Number(el.value));

  $("pair").addEventListener("click", async () => {
    const port = Number($<HTMLInputElement>("port").value) || 47631;
    await saveSettings({ token: $<HTMLInputElement>("token").value.trim(), port });
    $("status").textContent = "正在连接…";
    await refresh(true);
  });

  $("tab-audio").addEventListener("click", async () => {
    const busy = status && (status.tabAudio.state === "running" || status.tabAudio.state === "starting");
    if (busy) {
      await chrome.runtime.sendMessage({ type: "tab-audio-stop" });
      return refresh();
    }
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab?.id) return;
    $("tab-note").textContent = "正在启动…（首次加载模型需要几秒）";
    try {
      // Must run here: opening the popup is the invocation that allows capturing this tab.
      const streamId = await tabStreamId(tab.id);
      const reply = await chrome.runtime.sendMessage({ type: "tab-audio-start", tabId: tab.id, streamId });
      if (!reply?.ok) $("tab-note").textContent = ERROR_TEXT[reply?.error] ?? reply?.error ?? "启动失败";
    } catch (e) {
      $("tab-note").textContent = `${ERROR_TEXT.capture_failed}：${(e as Error).message ?? e}`;
    }
    await refresh();
  });

  await refresh();
  setInterval(() => void refresh(), 1500);
}

void init();
