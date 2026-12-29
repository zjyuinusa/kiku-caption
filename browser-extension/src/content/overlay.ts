// The bilingual overlay over the page's main video. Static on YouTube (with site captions);
// injected into other tabs when tab audio starts. Two sources: site captions aligned to
// video.currentTime (seeking, rate changes and pauses follow automatically), and live captions
// from tab audio (partial greyed, final + translation).

import { DEFAULTS, loadSettings, saveSettings, type ContentMessage, type Settings } from "../lib/settings.ts";
import { YouTubeCaptions } from "./youtube.ts";

declare global {
  interface Window {
    __kikuOverlay?: boolean;
  }
}

const NOTES: Record<string, string> = {
  unauthorized: "配对码不正确：请在插件弹窗重新输入 KikuCaption 显示的配对码",
  unreachable: "无法连接 KikuCaption（设置 → 浏览器插件 是否已启用？）",
  no_token: "尚未与 KikuCaption 配对（点击插件图标）",
  translation_unavailable: "KikuCaption 没有配置翻译服务商",
  youtube_translation_unavailable: "这条字幕没有 YouTube 翻译，改用 KikuCaption 翻译",
  audio_unavailable: "KikuCaption 正在开会，暂时不能识别标签页音频",
  meeting_started: "KikuCaption 开始了会议，标签页识别已停止",
  audio_busy: "另一个标签页正在识别",
  engine_unavailable: "KikuCaption 无法启动识别（模型或设置）",
  none: "此视频没有字幕 · 点击插件图标开始识别标签页音频（Alt+Shift+L）",
  capture_failed: "无法捕获标签页音频",
};

type LiveLine = { seq: number; text: string; translation?: string; failed?: boolean };

(() => {
  if (window.__kikuOverlay) return;
  window.__kikuOverlay = true;

  let settings: Settings = { ...DEFAULTS };
  const isYouTube = /(^|\.)youtube\.com$/.test(location.hostname);
  const live = { state: "idle" as string, error: "", finals: [] as LiveLine[], partial: "", until: 0 };
  let flash = { text: "", until: 0 };

  // ----- DOM (shadow root keeps page styles out) -----
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:0;top:0;width:0;height:0;z-index:2147483646;pointer-events:none;";
  const root = host.attachShadow({ mode: "closed" });
  root.innerHTML = `
    <style>
      .box { position: fixed; transform: translate(-50%, -100%); max-width: 86vw; pointer-events: auto; cursor: move;
             text-align: center; font-family: "Segoe UI", "Microsoft YaHei UI", "Yu Gothic UI", sans-serif; line-height: 1.35;
             user-select: none; touch-action: none; }
      .line { display: block; width: fit-content; margin: 2px auto; padding: 2px 10px; border-radius: 6px;
              background: rgba(8, 8, 8, 0.72); color: #f5f5f5; white-space: pre-wrap; text-shadow: 0 1px 2px #000; }
      .tr { color: #8fd3ff; font-size: 0.92em; }
      .partial { opacity: 0.55; font-style: italic; }
      .note { font-size: 0.62em; color: #ffd27a; }
      .hidden { display: none; }
    </style>
    <div class="box hidden"><span class="line orig"></span><span class="line partial"></span><span class="line tr"></span><span class="line note"></span></div>`;
  const box = root.querySelector(".box") as HTMLDivElement;
  const origEl = root.querySelector(".orig") as HTMLSpanElement;
  const partialEl = root.querySelector(".partial") as HTMLSpanElement;
  const trEl = root.querySelector(".tr") as HTMLSpanElement;
  const noteEl = root.querySelector(".note") as HTMLSpanElement;
  // Native captions would duplicate ours.
  const hideNative = document.createElement("style");
  hideNative.textContent = ".ytp-caption-window-container { display: none !important; }";

  const yt = isYouTube ? new YouTubeCaptions(() => settings, () => {}) : null;

  function mount() {
    // In fullscreen only the fullscreen element is painted; a <video> itself cannot hold children.
    const fs = document.fullscreenElement;
    const parent = fs && fs.tagName !== "VIDEO" ? fs : document.body ?? document.documentElement;
    if (host.parentNode !== parent) parent.appendChild(host);
  }

  let cached: { video: HTMLVideoElement | null; at: number } = { video: null, at: 0 };

  /** The page's main video, looked up at most twice a second. */
  function mainVideo(): HTMLVideoElement | null {
    const now = performance.now();
    if (now - cached.at < 500 && (!cached.video || cached.video.isConnected)) return cached.video;
    cached = { video: findVideo(), at: now };
    return cached.video;
  }

  function findVideo(): HTMLVideoElement | null {
    if (isYouTube) {
      const v = document.querySelector<HTMLVideoElement>("#movie_player video.html5-main-video");
      if (v) return v;
    }
    let best: HTMLVideoElement | null = null;
    let area = 0;
    for (const v of Array.from(document.querySelectorAll("video"))) {
      const r = v.getBoundingClientRect();
      const a = r.width * r.height;
      if (a > area && r.width > 120 && r.height > 60) {
        best = v;
        area = a;
      }
    }
    return best;
  }

  function adShowing(): boolean {
    return isYouTube && !!document.querySelector("#movie_player.ad-showing");
  }

  function setText(el: HTMLElement, text: string | undefined) {
    const t = text ?? "";
    if (el.textContent !== t) el.textContent = t;
    el.classList.toggle("hidden", !t);
  }

  // ----- render loop -----
  function frame() {
    requestAnimationFrame(frame);
    mount();
    const video = mainVideo();
    const liveOn = live.state === "running" || live.state === "starting" || Date.now() < live.until;
    const siteOn = !!yt && settings.source !== "tab" && yt.cues.length > 0;
    if (siteOn && settings.overlayEnabled && !liveOn) {
      if (!hideNative.isConnected) document.head?.appendChild(hideNative);
    } else if (hideNative.isConnected) {
      hideNative.remove();
    }
    if (!settings.overlayEnabled || !video || adShowing()) {
      box.classList.add("hidden");
      return;
    }
    const r = video.getBoundingClientRect();
    if (r.width < 50 || r.height < 30) {
      box.classList.add("hidden");
      return;
    }
    const scale = Math.max(0.8, Math.min(2.2, r.height / 540));
    box.style.left = `${r.left + settings.posX * r.width}px`;
    box.style.top = `${r.top + settings.posY * r.height}px`;
    box.style.fontSize = `${Math.round(settings.fontSize * scale)}px`;

    let orig = "";
    let tr: string | undefined;
    let partial = "";
    let note = Date.now() < flash.until ? flash.text : "";
    if (liveOn) {
      const last = live.finals[live.finals.length - 1];
      orig = last?.text ?? "";
      tr = last?.translation;
      partial = live.partial;
      if (live.state === "starting" && !orig) note = note || "正在连接 KikuCaption…";
      if (live.state === "error") note = NOTES[live.error] ?? live.error;
    } else if (yt && settings.source !== "tab") {
      yt.pump(video.currentTime);
      const cue = yt.at(video.currentTime);
      orig = cue?.text ?? "";
      tr = cue?.translation;
      if (!note && yt.note) note = NOTES[yt.note] ?? yt.note;
      if (!note && yt.status === "none" && settings.source === "auto" && video.currentTime < 15) note = NOTES.none;
    }
    setText(origEl, settings.showOriginal ? orig : "");
    setText(partialEl, settings.showOriginal ? partial : "");
    setText(trEl, settings.showTranslation ? tr : "");
    setText(noteEl, note);
    box.classList.toggle("hidden", !(origEl.textContent || partialEl.textContent || trEl.textContent || noteEl.textContent));
  }

  // ----- dragging -----
  box.addEventListener("pointerdown", (e: PointerEvent) => {
    const video = mainVideo();
    if (!video) return;
    e.preventDefault();
    e.stopPropagation();
    box.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      const r = video.getBoundingClientRect();
      const bh = box.getBoundingClientRect().height;
      settings.posX = Math.max(0.05, Math.min(0.95, (ev.clientX - r.left) / r.width));
      settings.posY = Math.max(0.1, Math.min(1, (ev.clientY - r.top + bh / 2) / r.height));
    };
    const up = () => {
      box.removeEventListener("pointermove", move);
      box.removeEventListener("pointerup", up);
      void saveSettings({ posX: settings.posX, posY: settings.posY });
    };
    box.addEventListener("pointermove", move);
    box.addEventListener("pointerup", up);
  });
  // Clicks on the overlay must not pause the video underneath.
  box.addEventListener("click", (e) => e.stopPropagation());

  // ----- messages -----
  function onLive(msg: Record<string, unknown>) {
    switch (msg.type) {
      case "partial":
        live.partial = `${msg.stable ?? ""}${msg.text ?? ""}`;
        break;
      case "final":
        live.finals.push({ seq: Number(msg.seq), text: String(msg.text ?? "") });
        if (live.finals.length > 3) live.finals.shift();
        live.partial = "";
        break;
      case "translation": {
        const line = live.finals.find((l) => l.seq === Number(msg.seq));
        if (line) line.translation = String(msg.text ?? "");
        break;
      }
      case "translation_failed": {
        const line = live.finals.find((l) => l.seq === Number(msg.seq));
        if (line) line.failed = true;
        break;
      }
      case "error":
        flash = { text: NOTES[String(msg.code)] ?? String(msg.message ?? msg.code), until: Date.now() + 5_000 };
        break;
    }
  }

  chrome.runtime.onMessage.addListener((raw: unknown, _sender, reply) => {
    const msg = raw as ContentMessage | { type: "ping" };
    if (msg.type === "ping") {
      reply(true);
      return false;
    }
    if (msg.type === "live") onLive(msg.msg);
    else if (msg.type === "live-state") {
      const was = live.state;
      live.state = msg.state;
      live.error = msg.error ?? "";
      if (msg.state === "starting") {
        live.finals = [];
        live.partial = "";
      }
      if (msg.state === "idle" && was === "running") {
        // Keep the last lines a moment; say why it stopped when KikuCaption ended it.
        live.until = Date.now() + 4_000;
        live.partial = "";
        if (msg.error && NOTES[msg.error]) flash = { text: NOTES[msg.error], until: Date.now() + 6_000 };
      }
    } else if (msg.type === "overlay-toggle") {
      settings.overlayEnabled = !settings.overlayEnabled;
      void saveSettings({ overlayEnabled: settings.overlayEnabled });
    }
    return false;
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local") return;
    for (const [k, v] of Object.entries(changes)) (settings as Record<string, unknown>)[k] = v.newValue ?? (DEFAULTS as Record<string, unknown>)[k];
    if (changes.targetLanguage || changes.engine) void yt?.translateTrack();
  });

  void loadSettings().then((s) => {
    settings = s;
    requestAnimationFrame(frame);
  });
})();
