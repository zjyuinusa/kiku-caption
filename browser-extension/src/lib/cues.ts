// Caption cues: parsing YouTube timedtext bodies (json3, srv3, format 1), merging auto-generated
// fragments into readable lines, finding the cue at a playback time, and aligning a translated
// track to the original cues. Pure functions; times are seconds.

export type Cue = { start: number; end: number; text: string };

type Json3Seg = { utf8?: string; tOffsetMs?: number };
type Json3Event = { tStartMs?: number; dDurationMs?: number; segs?: Json3Seg[]; aAppend?: number };

/** Parses a json3 body. Window/style events (no `segs`) and empty lines are skipped. */
export function parseJson3(body: string): Cue[] {
  let data: { events?: Json3Event[] };
  try {
    data = JSON.parse(body);
  } catch {
    return [];
  }
  const out: Cue[] = [];
  for (const ev of data.events ?? []) {
    if (!Array.isArray(ev.segs) || typeof ev.tStartMs !== "number") continue;
    const text = clean(ev.segs.map((s) => s.utf8 ?? "").join(""));
    if (!text) continue;
    const start = ev.tStartMs / 1000;
    const end = (ev.tStartMs + (ev.dDurationMs ?? 0)) / 1000;
    out.push({ start, end: Math.max(end, start + 0.2), text });
  }
  return sortCues(out);
}

/** Parses srv3 (`<p t="ms" d="ms">`) or format 1 (`<text start="s" dur="s">`) XML. */
export function parseTimedtextXml(body: string): Cue[] {
  const out: Cue[] = [];
  const attr = (attrs: string, name: string): number | null => {
    const m = new RegExp(`\\b${name}="([0-9.]+)"`).exec(attrs);
    return m ? Number(m[1]) : null;
  };
  for (const m of body.matchAll(/<p\b([^>]*)>([\s\S]*?)<\/p>/g)) {
    const t = attr(m[1], "t");
    if (t === null) continue;
    const d = attr(m[1], "d") ?? 0;
    const text = clean(decodeEntities(m[2].replace(/<br\s*\/?>/g, " ").replace(/<[^>]+>/g, "")));
    if (text) out.push({ start: t / 1000, end: Math.max((t + d) / 1000, t / 1000 + 0.2), text });
  }
  if (out.length === 0) {
    for (const m of body.matchAll(/<text\b([^>]*)>([\s\S]*?)<\/text>/g)) {
      const start = attr(m[1], "start");
      if (start === null) continue;
      const dur = attr(m[1], "dur") ?? 0;
      const text = clean(decodeEntities(decodeEntities(m[2].replace(/<[^>]+>/g, ""))));
      if (text) out.push({ start, end: Math.max(start + dur, start + 0.2), text });
    }
  }
  return sortCues(out);
}

/** json3 when the body is JSON, otherwise XML. */
export function parseTimedtext(body: string): Cue[] {
  const head = body.trimStart()[0];
  if (head === "{") return parseJson3(body);
  if (head === "<") return parseTimedtextXml(body);
  return [];
}

function clean(text: string): string {
  return text.replace(/[\u200b\u200e\u200f]/g, "").replace(/\s+/g, " ").trim();
}

function decodeEntities(s: string): string {
  return s
    .replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(Number(n)))
    .replace(/&#x([0-9a-f]+);/gi, (_, n) => String.fromCodePoint(parseInt(n, 16)))
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

function sortCues(cues: Cue[]): Cue[] {
  return cues.sort((a, b) => a.start - b.start || a.end - b.end);
}

export type MergeOptions = { maxGap: number; maxChars: number; maxDuration: number };
const MERGE_DEFAULTS: MergeOptions = { maxGap: 0.8, maxChars: 90, maxDuration: 7 };

const SENTENCE_END = /[.!?。！？…]["'」』)）]?$/;
const CJK = /[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/;

/**
 * Auto-generated (ASR) tracks arrive as short overlapping fragments of a rolling window. Ends are
 * clipped to the next start, then fragments are joined until a sentence ends, a pause, or the
 * length/duration limit.
 */
export function mergeAsrCues(cues: Cue[], options: Partial<MergeOptions> = {}): Cue[] {
  const o = { ...MERGE_DEFAULTS, ...options };
  const clipped = cues.map((c, i) => {
    const next = cues[i + 1];
    return next && next.start < c.end && next.start > c.start ? { ...c, end: next.start } : { ...c };
  });
  const out: Cue[] = [];
  let cur: Cue | null = null;
  for (const c of clipped) {
    if (cur) {
      const gap = c.start - cur.end;
      const joined = join(cur.text, c.text);
      const closed = SENTENCE_END.test(cur.text);
      if (!closed && gap <= o.maxGap && joined.length <= o.maxChars && c.end - cur.start <= o.maxDuration) {
        cur = { start: cur.start, end: Math.max(cur.end, c.end), text: joined };
        continue;
      }
      out.push(cur);
    }
    cur = { ...c };
  }
  if (cur) out.push(cur);
  return out;
}

/** Joins two fragments: no space between CJK characters, one space otherwise. */
function join(a: string, b: string): string {
  if (!a) return b;
  if (!b) return a;
  return CJK.test(a.slice(-1)) && CJK.test(b[0]) ? a + b : `${a} ${b}`;
}

/** Index of the cue showing at `t` (latest start ≤ t whose end > t), or -1. */
export function cueIndexAt(cues: Cue[], t: number): number {
  let lo = 0;
  let hi = cues.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (cues[mid].start <= t) {
      found = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  // Overlapping cues: walk back to one that still covers t.
  for (let i = found; i >= 0 && i > found - 4; i--) {
    if (cues[i].end > t) return i;
  }
  return -1;
}

/** Index of the first cue that ends after `t` (the current or the next one), or cues.length. */
export function cueIndexFrom(cues: Cue[], t: number): number {
  let lo = 0;
  let hi = cues.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (cues[mid].end <= t) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/**
 * The translated text for each original cue: translated cues whose midpoint falls inside the cue,
 * joined; a cue that gets none takes the translated cue it overlaps most. YouTube's machine
 * translation keeps the original event timings, so this is usually one-to-one.
 */
export function alignTranslations(cues: Cue[], translated: Cue[]): string[] {
  const out: string[][] = cues.map(() => []);
  for (const tc of translated) {
    const i = cueIndexAt(cues, (tc.start + tc.end) / 2);
    if (i >= 0) out[i].push(tc.text);
  }
  return cues.map((c, i) => {
    if (out[i].length) return out[i].reduce(join, "");
    let best = -1;
    let bestOverlap = 0;
    translated.forEach((tc, j) => {
      const overlap = Math.min(c.end, tc.end) - Math.max(c.start, tc.start);
      if (overlap > bestOverlap) {
        best = j;
        bestOverlap = overlap;
      }
    });
    return best >= 0 ? translated[best].text : "";
  });
}
