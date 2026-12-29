import { test } from "node:test";
import assert from "node:assert/strict";
import { nextBatch } from "../src/lib/schedule.ts";
import type { Cue } from "../src/lib/cues.ts";

const cues: Cue[] = Array.from({ length: 50 }, (_, i) => ({ start: i * 2, end: i * 2 + 2, text: `line ${i}` }));
const fresh = () => ({ done: new Set<number>(), pending: new Set<number>() });

test("starts at the current cue with preceding context", () => {
  const b = nextBatch(cues, fresh(), 21, { batch: 4, context: 2 });
  assert.deepEqual(b, { ids: [10, 11, 12, 13], context: ["line 8", "line 9"] });
});

test("skips done and pending cues, stops a run at the next busy cue", () => {
  const s = fresh();
  [10, 11].forEach((i) => s.done.add(i));
  s.pending.add(14);
  const b = nextBatch(cues, s, 21, { batch: 12 });
  // Current cue taken: fill the window from `behind` (8, 9), stopping at 10.
  assert.deepEqual(b?.ids, [8, 9]);
});

test("returns null when the window is covered", () => {
  const s = fresh();
  for (let i = 0; i < 50; i++) s.done.add(i);
  assert.equal(nextBatch(cues, s, 30), null);
  assert.equal(nextBatch([], fresh(), 0), null);
});

test("after the last cue, schedules the tail", () => {
  const b = nextBatch(cues, fresh(), 500, { batch: 3, behind: 2 });
  assert.deepEqual(b?.ids, [49]);
});
