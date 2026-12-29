// Which site-caption cues to send to KikuCaption for translation next: the ones around the
// playback position first, in batches of neighbouring cues with a few preceding lines as context.

import { cueIndexFrom, type Cue } from "./cues.ts";

export type ScheduleOptions = {
  /** Cues before the current one that still matter (seeking back a little). */
  behind: number;
  /** Cues ahead of the current one to have ready. */
  ahead: number;
  /** Cues per request. */
  batch: number;
  /** Preceding lines sent as context. */
  context: number;
};

export const SCHEDULE_DEFAULTS: ScheduleOptions = { behind: 2, ahead: 30, batch: 12, context: 3 };

/** `done`: translated (or given up on); `pending`: requested and not answered yet. */
export type ScheduleState = { done: Set<number>; pending: Set<number> };

export type Batch = { ids: number[]; context: string[] };

/**
 * The next batch: starting at the first cue in the window around `time` that is neither done nor
 * pending, then the following cues while they are also free (a run, so the model sees them in
 * order). `null` when the window is covered.
 */
export function nextBatch(cues: Cue[], state: ScheduleState, time: number, options: Partial<ScheduleOptions> = {}): Batch | null {
  const o = { ...SCHEDULE_DEFAULTS, ...options };
  if (cues.length === 0) return null;
  const here = Math.min(cueIndexFrom(cues, time), cues.length - 1);
  const from = Math.max(0, here - o.behind);
  const to = Math.min(cues.length - 1, here + o.ahead);
  const free = (i: number) => !state.done.has(i) && !state.pending.has(i);
  // The current cue first, then the rest of the window in order.
  let first = -1;
  if (free(here)) first = here;
  else {
    for (let i = from; i <= to; i++) {
      if (free(i)) {
        first = i;
        break;
      }
    }
  }
  if (first < 0) return null;
  const ids: number[] = [];
  for (let i = first; i <= to && ids.length < o.batch && free(i); i++) ids.push(i);
  const context = cues.slice(Math.max(0, first - o.context), first).map((c) => c.text);
  return { ids, context };
}
