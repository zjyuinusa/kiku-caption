// MAIN-world script on YouTube (document_start). It sees the player's own `/api/timedtext`
// requests — which carry tokens (`pot`, signatures) that a direct request lacks — and hands the
// responses to the isolated overlay script with window.postMessage. It also answers three requests
// from that script: re-fetch a timedtext URL (for `tlang`), list the caption tracks, and turn a
// track on so the player fetches it.
//
// This file and lib/timedtext.ts are the only places that know YouTube internals. Nothing secret
// passes through here: only caption text and track metadata (the page could read those anyway).

import { isTimedtextUrl } from "../lib/timedtext.ts";

type Player = HTMLElement & {
  getPlayerResponse?: () => { captions?: { playerCaptionsTracklistRenderer?: { captionTracks?: RawTrack[] } } };
  getVideoData?: () => { video_id?: string };
  loadModule?: (name: string) => void;
  setOption?: (module: string, option: string, value: unknown) => void;
};
type RawTrack = { languageCode?: string; kind?: string; vssId?: string; name?: { simpleText?: string; runs?: { text?: string }[] } };

(() => {
  const w = window as unknown as { __kikuMain?: boolean };
  if (w.__kikuMain) return;
  w.__kikuMain = true;

  const post = (data: Record<string, unknown>) => window.postMessage({ __kiku: "main", ...data }, location.origin);
  const report = (url: string, text: string) => {
    if (text) post({ type: "timedtext", url, text });
  };

  const originalFetch = window.fetch;
  window.fetch = async function (this: unknown, input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
    const response = await originalFetch.call(this, input, init);
    try {
      const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
      if (isTimedtextUrl(url) && response.ok) {
        response
          .clone()
          .text()
          .then((t) => report(new URL(url, location.href).href, t))
          .catch(() => {});
      }
    } catch {
      // never break the page
    }
    return response;
  } as typeof window.fetch;

  const open = XMLHttpRequest.prototype.open;
  const send = XMLHttpRequest.prototype.send;
  const urls = new WeakMap<XMLHttpRequest, string>();
  XMLHttpRequest.prototype.open = function (this: XMLHttpRequest, method: string, url: string | URL, ...rest: unknown[]) {
    try {
      urls.set(this, new URL(String(url), location.href).href);
    } catch {
      // keep going
    }
    return (open as (...a: unknown[]) => void).call(this, method, url, ...rest);
  } as typeof XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.send = function (this: XMLHttpRequest, body?: Document | XMLHttpRequestBodyInit | null) {
    const url = urls.get(this);
    if (url && isTimedtextUrl(url)) {
      this.addEventListener("load", () => {
        try {
          if (this.status !== 200) return;
          if (this.responseType === "" || this.responseType === "text") report(url, this.responseText);
          else if (this.responseType === "json") report(url, JSON.stringify(this.response));
        } catch {
          // ignore
        }
      });
    }
    return send.call(this, body);
  };

  const player = () => document.getElementById("movie_player") as Player | null;

  window.addEventListener("message", (ev: MessageEvent) => {
    if (ev.source !== window || ev.origin !== location.origin) return;
    const m = ev.data as { __kiku?: string; type?: string; id?: number; url?: string; languageCode?: string; kind?: string };
    if (!m || m.__kiku !== "iso" || typeof m.id !== "number") return;
    const id = m.id;
    if (m.type === "fetch" && typeof m.url === "string" && isTimedtextUrl(m.url)) {
      originalFetch(m.url, { credentials: "include" })
        .then(async (r) => post({ type: "reply", id, ok: r.ok, text: r.ok ? await r.text() : "" }))
        .catch(() => post({ type: "reply", id, ok: false, text: "" }));
    } else if (m.type === "tracks") {
      const p = player();
      const raw = p?.getPlayerResponse?.()?.captions?.playerCaptionsTracklistRenderer?.captionTracks ?? [];
      const tracks = raw.map((t) => ({
        languageCode: t.languageCode ?? "",
        kind: t.kind ?? "",
        vssId: t.vssId ?? "",
        name: t.name?.simpleText ?? t.name?.runs?.map((r) => r.text ?? "").join("") ?? "",
      }));
      post({ type: "reply", id, ok: true, videoId: p?.getVideoData?.()?.video_id ?? "", tracks });
    } else if (m.type === "enable" && typeof m.languageCode === "string") {
      const p = player();
      try {
        p?.loadModule?.("captions");
        const track: Record<string, string> = { languageCode: m.languageCode };
        if (m.kind) track.kind = m.kind;
        p?.setOption?.("captions", "track", track);
        post({ type: "reply", id, ok: !!p?.setOption });
      } catch {
        post({ type: "reply", id, ok: false });
      }
    }
  });
})();
