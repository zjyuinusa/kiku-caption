import { test } from "node:test";
import assert from "node:assert/strict";
import { alignTranslations, cueIndexAt, cueIndexFrom, mergeAsrCues, parseJson3, parseTimedtext, parseTimedtextXml, type Cue } from "../src/lib/cues.ts";

const json3 = JSON.stringify({
  wireMagic: "pb3",
  events: [
    { tStartMs: 0, dDurationMs: 99999, id: 1, wpWinPosId: 1, wsWinStyleId: 1 },
    { tStartMs: 1200, dDurationMs: 2000, segs: [{ utf8: "Hello " }, { utf8: "world", tOffsetMs: 400 }] },
    { tStartMs: 3300, dDurationMs: 10, aAppend: 1, segs: [{ utf8: "\n" }] },
    { tStartMs: 500, dDurationMs: 600, segs: [{ utf8: "first\u200b" }] },
    { tStartMs: 4000, dDurationMs: 1500, segs: [{ utf8: "  two\nlines  " }] },
  ],
});

test("parseJson3 skips window and empty events, joins segs, sorts", () => {
  assert.deepEqual(parseJson3(json3), [
    { start: 0.5, end: 1.1, text: "first" },
    { start: 1.2, end: 3.2, text: "Hello world" },
    { start: 4, end: 5.5, text: "two lines" },
  ]);
});

test("parseJson3 tolerates bad input", () => {
  assert.deepEqual(parseJson3("not json"), []);
  assert.deepEqual(parseJson3("{}"), []);
  // Zero-length events get a minimum duration.
  assert.deepEqual(parseJson3(JSON.stringify({ events: [{ tStartMs: 1000, segs: [{ utf8: "x" }] }] })), [{ start: 1, end: 1.2, text: "x" }]);
});

test("parseTimedtextXml reads srv3 and format 1", () => {
  const srv3 = `<?xml version="1.0"?><timedtext format="3"><body><p t="1000" d="1500">Tom &amp; <s>Jerry</s><br/>run</p><p t="3000" d="500"></p></body></timedtext>`;
  assert.deepEqual(parseTimedtextXml(srv3), [{ start: 1, end: 2.5, text: "Tom & Jerry run" }]);
  const f1 = `<transcript><text start="2.5" dur="1.25">It&amp;#39;s here</text></transcript>`;
  assert.deepEqual(parseTimedtextXml(f1), [{ start: 2.5, end: 3.75, text: "It's here" }]);
  assert.equal(parseTimedtext(f1).length, 1);
  assert.equal(parseTimedtext(json3).length, 3);
  assert.deepEqual(parseTimedtext(""), []);
});

test("mergeAsrCues joins rolling fragments into sentences", () => {
  const frags: Cue[] = [
    { start: 0, end: 2, text: "so today we" },
    { start: 1, end: 3, text: "are going to" },
    { start: 2, end: 4, text: "talk about rust." },
    { start: 4.1, end: 5, text: "Next topic" },
    { start: 7, end: 8, text: "after a pause" },
  ];
  assert.deepEqual(mergeAsrCues(frags), [
    { start: 0, end: 4, text: "so today we are going to talk about rust." },
    { start: 4.1, end: 5, text: "Next topic" },
    { start: 7, end: 8, text: "after a pause" },
  ]);
});

test("mergeAsrCues joins CJK without spaces and respects limits", () => {
  const ja: Cue[] = [
    { start: 0, end: 1, text: "今日は" },
    { start: 1, end: 2, text: "いい天気" },
  ];
  assert.equal(mergeAsrCues(ja)[0].text, "今日はいい天気");
  const long: Cue[] = Array.from({ length: 10 }, (_, i) => ({ start: i, end: i + 1, text: "word" }));
  const merged = mergeAsrCues(long, { maxDuration: 3 });
  assert.ok(merged.length > 1);
  assert.ok(merged.every((c) => c.end - c.start <= 3));
});

const cues: Cue[] = [
  { start: 0, end: 2, text: "a" },
  { start: 2, end: 4, text: "b" },
  { start: 5, end: 7, text: "c" },
];

test("cueIndexAt finds the showing cue, -1 in gaps", () => {
  assert.equal(cueIndexAt(cues, -1), -1);
  assert.equal(cueIndexAt(cues, 0), 0);
  assert.equal(cueIndexAt(cues, 1.99), 0);
  assert.equal(cueIndexAt(cues, 2), 1);
  assert.equal(cueIndexAt(cues, 4.5), -1);
  assert.equal(cueIndexAt(cues, 6), 2);
  assert.equal(cueIndexAt(cues, 7), -1);
  assert.equal(cueIndexAt([], 1), -1);
  // Overlap: the later cue that still covers t wins, an earlier long one is found too.
  const overlap: Cue[] = [
    { start: 0, end: 10, text: "long" },
    { start: 1, end: 2, text: "short" },
  ];
  assert.equal(cueIndexAt(overlap, 1.5), 1);
  assert.equal(cueIndexAt(overlap, 5), 0);
});

test("cueIndexFrom returns the current or next cue", () => {
  assert.equal(cueIndexFrom(cues, 0), 0);
  assert.equal(cueIndexFrom(cues, 3), 1);
  assert.equal(cueIndexFrom(cues, 4.5), 2);
  assert.equal(cueIndexFrom(cues, 9), 3);
});

test("alignTranslations maps by midpoint, then by overlap", () => {
  const tr: Cue[] = [
    { start: 0, end: 2, text: "A" },
    { start: 2, end: 3, text: "B1" },
    { start: 3, end: 4, text: "B2" },
    { start: 4.6, end: 5.2, text: "C" }, // midpoint in the gap → overlap fallback
  ];
  assert.deepEqual(alignTranslations(cues, tr), ["A", "B1 B2", "C"]);
  assert.deepEqual(alignTranslations(cues, []), ["", "", ""]);
});
