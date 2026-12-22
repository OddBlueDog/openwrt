// How finely the traffic map's ball is drawn. It's the one part of the map a
// weak or busy graphics chip can be too slow for, so when frames come late it
// gets coarser, a step at a time, for as long as that helps. When it doesn't,
// the ball wasn't what held them up: a screen saving power shows 30 a second
// whatever is drawn, and gets the fine ball back.

export interface Fine {
  /** Its pixels to one of the canvas's, 0.5 to 1. */
  fine: number;
  /** Drawn afresh every so many frames; 0: too much for this chip at any size. */
  every: number;
}
const STEPS: readonly Fine[] = [
  { fine: 1, every: 1 },
  { fine: 0.75, every: 1 },
  { fine: 0.5, every: 1 },
  { fine: 0.5, every: 2 },
  { fine: 0.5, every: 3 },
];
const NOT_AT_ALL: Fine = { fine: 0.5, every: 0 };

/** Each look at how it goes, seconds: long enough that one late frame doesn't count for much. */
const LOOK_S = 2;
/** Slower than this a frame is late, and than this too slow to go on with. */
const LATE_S = 0.027;
const HOPELESS_S = 0.04;
/** A step that helped makes frames at least this much shorter. */
const HELPED = 0.9;

export function fineness(): { step: (seconds: number) => void; now: () => Fine } {
  let at = 0;
  let given: Fine | undefined;
  /** How long a frame took before the last step down. */
  let before: number | undefined;
  let [seen, frames] = [0, 0];
  return {
    step(seconds) {
      if (given !== undefined) return;
      seen += seconds;
      frames++;
      if (seen < LOOK_S) return;
      const each = seen / frames;
      [seen, frames] = [0, 0];
      if (before !== undefined && each > before * HELPED) {
        given = STEPS[0];
        return;
      }
      before = undefined;
      if (each <= LATE_S) return;
      if (at < STEPS.length - 1) {
        at++;
        before = each;
      } else if (each > HOPELESS_S) given = NOT_AT_ALL;
    },
    now: () => given ?? STEPS[at] ?? NOT_AT_ALL,
  };
}
