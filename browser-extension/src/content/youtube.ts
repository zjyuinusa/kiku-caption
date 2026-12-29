// Site captions on YouTube (isolated world): the cues of the track the player loaded, and their
// translation — YouTube's own machine translation (`tlang` on the player's URL) or KikuCaption.

import { alignTranslations, cueIndexAt, mergeAsrCues, parseTimedtext, type Cue } from "../lib/cues.ts";
import { nextBatch, type ScheduleState } from "../lib/schedule.ts";
import { originalUrl, pickTrack, sameLanguage, trackInfo, translatedUrl, youtubeLang, type CaptionTrack } from "../lib/timedtext.ts";
import type { Settings } from "../lib/settings.ts";

export type SiteStatus = "waiting" | "ready" | "none" | "off";

type MainReply = { ok: boolean; text?: string; tracks?: CaptionTrack[]; videoId?: string };

let nextId = 1;
const waiting = new Map<number, (r: MainReply) => void>();

window.addEventListener("message", (ev: MessageEvent) => {
  if (ev.source !== window || ev.origin !== location.origin) return;
  const m = ev.data as { __kiku?: string; type?: string; id?: number } & MainReply;
  if (!m || m.__kiku !== "main" || m.type !== "reply" || typeof m.id !== "number") return;
  waiting.get(m.id)?.(m);
  waiting.delete(m.id);
});

/** Asks the MAIN-world script (yt-main.ts) and waits for its reply. */
function askMain(type: string, payload: Record<string, unknown> = {}, timeout = 15_000): Promise<MainReply> {
  const id = nextId++;
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      waiting.delete(id);
      resolve({ ok: false });
    }, timeout);
    waiting.set(id, (r) => {
      clearTimeout(timer);
      resolve(r);
    });
    window.postMessage({ __kiku: "iso", type, id, ...payload }, location.origin);
  });
}

export function currentVideoId(): string {
  try {
    const u = new URL(location.href);
    if (u.pathname === "/watch") return u.searchParams.get("v") ?? "";
    const m = /^\/(?:shorts|live|embed)\/([\w-]{6,})/.exec(u.pathname);
    return m ? m[1] : "";
  } catch {
    return "";
  }
}

export class YouTubeCaptions {
  status: SiteStatus = "waiting";
  /** Short note for the overlay when translation is not available. */
  note = "";
  cues: Cue[] = [];
  translations: (string | undefined)[] = [];
  private lang = "";
  private kind = "";
  private url = "";
  private videoId = "";
  private target = "";
  private engine = "";
  private sched: ScheduleState = { done: new Set(), pending: new Set() };
  private inflight = 0;
  private cooldownUntil = 0;
  private probeTimer: ReturnType<typeof setTimeout> | null = null;
  private generation = 0;
  private readonly settings: () => Settings;
  private readonly changed: () => void;

  constructor(settings: () => Settings, changed: () => void) {
    this.settings = settings;
    this.changed = changed;
    window.addEventListener("message", (ev: MessageEvent) => {
      if (ev.source !== window || ev.origin !== location.origin) return;
      const m = ev.data as { __kiku?: string; type?: string; url?: string; text?: string };
      if (m?.__kiku === "main" && m.type === "timedtext" && typeof m.url === "string" && typeof m.text === "string") {
        void this.onTimedtext(m.url, m.text);
      }
    });
    document.addEventListener("yt-navigate-finish", () => this.reset());
    this.reset();
  }

  /** A new video (or SPA navigation): forget the old track and look for the new one. */
  reset() {
    this.generation++;
    this.videoId = currentVideoId();
    this.cues = [];
    this.translations = [];
    this.url = "";
    this.lang = "";
    this.kind = "";
    this.note = "";
    this.sched = { done: new Set(), pending: new Set() };
    this.inflight = 0;
    this.status = this.videoId ? "waiting" : "off";
    if (this.probeTimer) clearTimeout(this.probeTimer);
    // If the player has not fetched captions by itself after a few seconds, turn a track on.
    if (this.videoId) this.probeTimer = setTimeout(() => void this.probe(), 3_000);
    this.changed();
  }

  private async probe() {
    if (this.cues.length || !this.videoId || this.settings().source === "tab") return;
    const gen = this.generation;
    const reply = await askMain("tracks");
    if (gen !== this.generation || this.cues.length) return;
    if (reply.videoId && reply.videoId !== this.videoId) return;
    const track = pickTrack(reply.tracks ?? [], this.settings().recognitionLanguage);
    if (!track) {
      this.status = "none";
      this.changed();
      return;
    }
    await askMain("enable", { languageCode: track.languageCode, kind: track.kind === "asr" ? "asr" : "" });
    // The player now fetches the track; onTimedtext picks it up. Give up after a while.
    setTimeout(() => {
      if (gen === this.generation && !this.cues.length) {
        this.status = "none";
        this.changed();
      }
    }, 8_000);
  }

  private async onTimedtext(url: string, body: string) {
    const info = trackInfo(url);
    const video = currentVideoId();
    if (video && info.videoId && info.videoId !== video) return;
    if (video !== this.videoId) this.reset();
    if (info.tlang) {
      // The viewer picked YouTube's auto-translate in the player: fetch the original track instead.
      if (this.cues.length) return;
      const reply = await askMain("fetch", { url: originalUrl(url) });
      if (reply.ok && reply.text) await this.onTimedtext(originalUrl(url), reply.text);
      return;
    }
    if (this.url && info.lang === this.lang && info.kind === this.kind) return;
    let cues = parseTimedtext(body);
    if (cues.length === 0) return;
    if (info.kind === "asr") cues = mergeAsrCues(cues);
    this.cues = cues;
    this.translations = new Array(cues.length);
    this.url = url;
    this.lang = info.lang;
    this.kind = info.kind;
    this.status = "ready";
    this.target = "";
    this.changed();
    await this.translateTrack();
  }

  /** (Re)starts translation when the track, target language or engine changed. */
  async translateTrack() {
    const s = this.settings();
    if (!this.cues.length) return;
    if (this.target === s.targetLanguage && this.engine === s.engine) return;
    this.target = s.targetLanguage;
    this.engine = s.engine;
    this.translations = new Array(this.cues.length);
    this.sched = { done: new Set(), pending: new Set() };
    this.inflight = 0;
    this.note = "";
    const gen = ++this.generation;
    if (sameLanguage(this.lang, s.targetLanguage)) {
      this.changed();
      return;
    }
    if (s.engine === "youtube") {
      const reply = await askMain("fetch", { url: translatedUrl(this.url, youtubeLang(s.targetLanguage)) });
      if (gen !== this.generation) return;
      const translated = reply.ok && reply.text ? parseTimedtext(reply.text) : [];
      if (translated.length) {
        this.translations = alignTranslations(this.cues, translated);
      } else {
        // tlang is not offered for every track; KikuCaption can still translate.
        this.note = "youtube_translation_unavailable";
        this.engine = "kiku";
      }
      this.changed();
    }
  }

  /** Called from the render loop: keeps KikuCaption translations ahead of playback. */
  pump(time: number) {
    if (this.engine !== "kiku" || !this.cues.length || sameLanguage(this.lang, this.target)) return;
    if (Date.now() < this.cooldownUntil) return;
    while (this.inflight < 2) {
      const batch = nextBatch(this.cues, this.sched, time);
      if (!batch) return;
      for (const i of batch.ids) this.sched.pending.add(i);
      this.inflight++;
      const gen = this.generation;
      const cues = batch.ids.map((i) => ({ id: i, text: this.cues[i].text }));
      chrome.runtime
        .sendMessage({ type: "translate", source: this.lang, target: this.target, cues, context: batch.context })
        .then((reply: { ok: boolean; cues?: { id: number; text?: string; error?: string }[]; error?: string }) => {
          if (gen !== this.generation) return;
          for (const i of batch.ids) this.sched.pending.delete(i);
          if (!reply?.ok) {
            // Not paired, KikuCaption closed, no translation provider...: retry later.
            this.note = reply?.error ?? "translation_failed";
            this.cooldownUntil = Date.now() + 15_000;
            return;
          }
          this.note = "";
          for (const c of reply.cues ?? []) {
            if (typeof c.text === "string") this.translations[c.id] = c.text;
            this.sched.done.add(c.id);
          }
          this.changed();
        })
        .catch(() => {
          for (const i of batch.ids) this.sched.pending.delete(i);
          this.cooldownUntil = Date.now() + 15_000;
        })
        .finally(() => {
          if (gen === this.generation) this.inflight--;
        });
    }
  }

  /** The cue showing at `time`, with its translation. */
  at(time: number): { text: string; translation?: string } | null {
    const i = cueIndexAt(this.cues, time);
    return i < 0 ? null : { text: this.cues[i].text, translation: this.translations[i] };
  }
}
