// Service worker: the control connection to KikuCaption (translation, status), the tab-audio
// session (an offscreen document does the capture), and message routing between popup, content
// scripts and the offscreen document. The pairing token never reaches a web page.

import { KikuClient, KikuError } from "./lib/client.ts";
import { loadSettings, tabStreamId, type ContentMessage, type Message, type OffscreenEvent, type StatusReply, type TabAudioState } from "./lib/settings.ts";

const VERSION = chrome.runtime.getManifest().version;
/** Close the control connection after this long without a request. */
const IDLE_MS = 120_000;

let client: KikuClient | null = null;
let connecting: Promise<KikuClient> | null = null;
let lastError = "";
let lastUsed = 0;
let keepalive: ReturnType<typeof setInterval> | null = null;
let tabAudio: TabAudioState = { tabId: null, state: "idle" };

function errorCode(e: unknown): string {
  return e instanceof KikuError ? e.code : String((e as Error)?.message ?? e);
}

async function getClient(): Promise<KikuClient> {
  lastUsed = Date.now();
  if (client?.connected) return client;
  if (connecting) return connecting;
  connecting = (async () => {
    const s = await loadSettings();
    if (!s.token.trim()) {
      lastError = "no_token";
      throw new KikuError("no_token", "not paired");
    }
    const c = new KikuClient({
      port: s.port,
      token: s.token.trim(),
      client: `kiku-extension/${VERSION}`,
      onClose: (state) => {
        if (client === c) client = null;
        if (state === "unauthorized") lastError = "unauthorized";
        stopKeepalive();
      },
    });
    try {
      await c.connect();
      client = c;
      lastError = "";
      startKeepalive();
      return c;
    } catch (e) {
      lastError = errorCode(e);
      throw e;
    } finally {
      connecting = null;
    }
  })();
  return connecting;
}

function startKeepalive() {
  stopKeepalive();
  // WebSocket traffic keeps the worker alive while it is in use; an idle connection is closed.
  keepalive = setInterval(() => {
    if (!client?.connected) return stopKeepalive();
    if (Date.now() - lastUsed > IDLE_MS && tabAudio.state !== "running") {
      client.close();
      client = null;
      return stopKeepalive();
    }
    try {
      client.send({ type: "ping" });
    } catch {
      // closed meanwhile
    }
  }, 20_000);
}

function stopKeepalive() {
  if (keepalive) clearInterval(keepalive);
  keepalive = null;
}

async function status(reconnect: boolean): Promise<StatusReply> {
  if (reconnect) {
    client?.close();
    client = null;
  }
  try {
    const c = await getClient();
    const w = c.welcome!;
    return { connection: "connected", error: "", server: w.server, mode: w.mode, languages: w.languages, translation: w.translation, audio: w.audio, tabAudio };
  } catch {
    return { connection: lastError === "no_token" ? "unpaired" : lastError || "unreachable", error: lastError, tabAudio };
  }
}

// ----- tab audio -----

async function ensureOffscreen() {
  const contexts = await chrome.runtime.getContexts({ contextTypes: [chrome.runtime.ContextType.OFFSCREEN_DOCUMENT] });
  if (contexts.length > 0) return;
  await chrome.offscreen.createDocument({
    url: "offscreen.html",
    reasons: [chrome.offscreen.Reason.USER_MEDIA],
    justification: "Capture the audio of the current tab for KikuCaption live captions.",
  });
}

/** The overlay runs on YouTube by manifest; elsewhere it is injected for the captioned tab. */
async function ensureOverlay(tabId: number) {
  try {
    if (await chrome.tabs.sendMessage(tabId, { type: "ping" })) return;
  } catch {
    // no content script yet
  }
  await chrome.scripting.executeScript({ target: { tabId }, files: ["overlay.js"] });
}

function toTab(tabId: number | null, msg: ContentMessage) {
  if (tabId === null) return;
  chrome.tabs.sendMessage(tabId, msg).catch(() => {});
}

async function startTabAudio(tabId: number, streamId: string) {
  if (tabAudio.state === "running" || tabAudio.state === "starting") await stopTabAudio();
  const s = await loadSettings();
  if (!s.token.trim()) throw new KikuError("no_token", "not paired");
  tabAudio = { tabId, state: "starting" };
  await ensureOverlay(tabId).catch(() => {});
  toTab(tabId, { type: "live-state", state: "starting" });
  await ensureOffscreen();
  const reply = await chrome.runtime.sendMessage({
    target: "offscreen",
    type: "start",
    streamId,
    port: s.port,
    token: s.token.trim(),
    client: `kiku-extension/${VERSION}`,
    language: s.recognitionLanguage,
    targetLanguage: s.targetLanguage,
    translate: s.showTranslation,
  });
  if (!reply?.ok) throw new KikuError(reply?.error ?? "capture_failed", "tab audio did not start");
}

async function stopTabAudio() {
  const tabId = tabAudio.tabId;
  try {
    await chrome.runtime.sendMessage({ target: "offscreen", type: "stop" });
  } catch {
    // no offscreen document
  }
  tabAudio = { tabId: null, state: "idle" };
  toTab(tabId, { type: "live-state", state: "idle" });
}

function onOffscreenEvent(ev: OffscreenEvent) {
  if (ev.kind === "state") {
    tabAudio = { ...tabAudio, state: ev.state, error: ev.error, language: ev.language ?? tabAudio.language };
    toTab(tabAudio.tabId, { type: "live-state", state: ev.state, error: ev.error });
    if (ev.state === "idle" || ev.state === "error") {
      const tabId = tabAudio.tabId;
      if (ev.state === "idle") tabAudio = { tabId: null, state: "idle" };
      void chrome.offscreen.closeDocument().catch(() => {});
      if (ev.state === "error") toTab(tabId, { type: "live-state", state: "error", error: ev.error });
    }
  } else {
    toTab(tabAudio.tabId, { type: "live", msg: ev.msg });
  }
}

// ----- routing -----

chrome.runtime.onMessage.addListener((raw: unknown, _sender, reply) => {
  const msg = raw as Message & { target?: string };
  if (msg.target === "offscreen") return false;
  switch (msg.type) {
    case "status":
      status(!!msg.reconnect).then(reply);
      return true;
    case "translate":
      getClient()
        .then((c) => c.translate(msg.source, msg.target, msg.cues, msg.context))
        .then((cues) => reply({ ok: true, cues }))
        .catch((e) => reply({ ok: false, error: errorCode(e) }));
      return true;
    case "tab-audio-start":
      startTabAudio(msg.tabId, msg.streamId)
        .then(() => reply({ ok: true }))
        .catch((e) => {
          tabAudio = { tabId: null, state: "error", error: errorCode(e) };
          reply({ ok: false, error: errorCode(e) });
        });
      return true;
    case "tab-audio-stop":
      stopTabAudio().then(() => reply({ ok: true }));
      return true;
    case "offscreen-event":
      onOffscreenEvent(msg.event);
      return false;
    default:
      return false;
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  if (tabId === tabAudio.tabId) void stopTabAudio();
});

chrome.commands.onCommand.addListener(async (command, tab) => {
  const target = tab ?? (await chrome.tabs.query({ active: true, currentWindow: true }))[0];
  if (!target?.id) return;
  if (command === "toggle-overlay") {
    toTab(target.id, { type: "overlay-toggle" });
  } else if (command === "toggle-tab-audio") {
    if (tabAudio.state === "running" || tabAudio.state === "starting") {
      await stopTabAudio();
      return;
    }
    // A keyboard shortcut counts as invoking the extension, which tabCapture requires.
    try {
      const streamId = await tabStreamId(target.id);
      await startTabAudio(target.id, streamId);
    } catch (e) {
      tabAudio = { tabId: target.id, state: "error", error: errorCode(e) };
      toTab(target.id, { type: "live-state", state: "error", error: errorCode(e) });
    }
  }
});
