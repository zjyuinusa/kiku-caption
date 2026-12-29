// Extension settings (chrome.storage.local) and the messages between its parts.

import { DEFAULT_PORT } from "./client.ts";

export type Source = "auto" | "site" | "tab";
export type Engine = "youtube" | "kiku";

export type Settings = {
  port: number;
  /** The pairing code shown in KikuCaption (Settings → 浏览器插件). */
  token: string;
  /** auto: site captions when the video has them (tab audio is started from the popup). */
  source: Source;
  /** Tab-audio recognition language (`auto` only in KikuCaption's API mode). */
  recognitionLanguage: string;
  targetLanguage: string;
  engine: Engine;
  overlayEnabled: boolean;
  showOriginal: boolean;
  showTranslation: boolean;
  fontSize: number;
  /** Overlay position: centre x and bottom y as fractions of the video box. */
  posX: number;
  posY: number;
};

export const DEFAULTS: Settings = {
  port: DEFAULT_PORT,
  token: "",
  source: "auto",
  recognitionLanguage: "ja",
  targetLanguage: "zh",
  engine: "youtube",
  overlayEnabled: true,
  showOriginal: true,
  showTranslation: true,
  fontSize: 22,
  posX: 0.5,
  posY: 0.88,
};

export async function loadSettings(): Promise<Settings> {
  const stored = (await chrome.storage.local.get(Object.keys(DEFAULTS) as (keyof Settings)[])) as Partial<Settings>;
  return { ...DEFAULTS, ...stored };
}

export async function saveSettings(patch: Partial<Settings>): Promise<void> {
  await chrome.storage.local.set(patch);
}

export type TabAudioState = { tabId: number | null; state: "idle" | "starting" | "running" | "error"; error?: string; language?: string };

export type StatusReply = {
  connection: string;
  error: string;
  server?: string;
  mode?: string;
  languages?: string[];
  translation?: boolean;
  audio?: { available: boolean; reason?: string };
  tabAudio: TabAudioState;
};

/** runtime messages (popup/content/offscreen ↔ background). */
export type Message =
  | { type: "status"; reconnect?: boolean }
  | { type: "translate"; source: string; target: string; cues: { id: number; text: string }[]; context: string[] }
  | { type: "tab-audio-start"; tabId: number; streamId: string }
  | { type: "tab-audio-stop" }
  | { type: "offscreen-event"; event: OffscreenEvent }
  | { type: "overlay-toggle" };

/** offscreen → background. */
export type OffscreenEvent =
  | { kind: "state"; state: TabAudioState["state"]; error?: string; language?: string }
  | { kind: "caption"; msg: Record<string, unknown> };

/** background → content (overlay). */
export type ContentMessage =
  | { type: "live"; msg: Record<string, unknown> }
  | { type: "live-state"; state: TabAudioState["state"]; error?: string }
  | { type: "overlay-toggle" };

/** A tab-capture stream id for `tabId`; only works while the extension was just invoked. */
export function tabStreamId(tabId: number): Promise<string> {
  return new Promise((resolve, reject) => {
    chrome.tabCapture.getMediaStreamId({ targetTabId: tabId }, (id) => {
      const err = chrome.runtime.lastError;
      if (err || !id) reject(new Error(err?.message ?? "capture_failed"));
      else resolve(id);
    });
  });
}
