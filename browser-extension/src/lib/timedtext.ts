// YouTube `/api/timedtext` URLs: recognising them, reading their track parameters and asking the
// same URL for YouTube's machine translation (`tlang`). Everything YouTube-URL-specific is here
// and in content/yt-main.ts, so a YouTube change touches only these two files.

export type TrackInfo = {
  videoId: string;
  lang: string;
  /** `asr` for auto-generated captions. */
  kind: string;
  /** Present when the player itself asked for a translation. */
  tlang: string;
  fmt: string;
};

export function isTimedtextUrl(url: string): boolean {
  try {
    const u = new URL(url, "https://www.youtube.com");
    return /(^|\.)youtube\.com$/.test(u.hostname) && u.pathname === "/api/timedtext";
  } catch {
    return false;
  }
}

export function trackInfo(url: string): TrackInfo {
  const p = new URL(url, "https://www.youtube.com").searchParams;
  return { videoId: p.get("v") ?? "", lang: p.get("lang") ?? "", kind: p.get("kind") ?? "", tlang: p.get("tlang") ?? "", fmt: p.get("fmt") ?? "" };
}

/**
 * The same request (all of the player's parameters, including `pot` and signatures) for the
 * translation into `tlang`, as json3. Direct requests without those parameters are refused by
 * YouTube, which is why the player's own URL is reused.
 */
export function translatedUrl(url: string, tlang: string): string {
  const u = new URL(url, "https://www.youtube.com");
  u.searchParams.set("tlang", tlang);
  u.searchParams.set("fmt", "json3");
  return u.toString();
}

/** The original-language variant of a URL the player requested with `tlang`. */
export function originalUrl(url: string): string {
  const u = new URL(url, "https://www.youtube.com");
  u.searchParams.delete("tlang");
  u.searchParams.set("fmt", "json3");
  return u.toString();
}

/** KikuCaption language codes → YouTube translation codes. */
export function youtubeLang(code: string): string {
  switch (code) {
    case "zh":
    case "zh-CN":
    case "zh-Hans":
      return "zh-Hans";
    case "zh-TW":
    case "zh-Hant":
      return "zh-Hant";
    default:
      return code;
  }
}

/** Same language family (`en-US` ~ `en`, `zh-Hans` ~ `zh`). */
export function sameLanguage(a: string, b: string): boolean {
  const head = (s: string) => s.toLowerCase().split(/[-_]/)[0];
  return !!a && !!b && head(a) === head(b);
}

export type CaptionTrack = { languageCode: string; kind?: string; name?: string; vssId?: string };

/**
 * The track to turn on when the player shows none: a manual track in the `preferred` language,
 * then an auto-generated one in it, then any manual track, then the first.
 */
export function pickTrack(tracks: CaptionTrack[], preferred: string): CaptionTrack | null {
  if (tracks.length === 0) return null;
  const manual = tracks.filter((t) => t.kind !== "asr");
  const wanted = (t: CaptionTrack) => preferred && preferred !== "auto" && sameLanguage(t.languageCode, preferred);
  return manual.find(wanted) ?? tracks.find(wanted) ?? manual[0] ?? tracks[0];
}
