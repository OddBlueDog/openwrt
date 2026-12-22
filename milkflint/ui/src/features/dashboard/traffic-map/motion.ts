// How things on the traffic map move from one reading to the next: springs.
// One that's stepped frame by frame, and a glide, the same spring as a
// function of the time. The rows are the page's and the streams that end at
// them are drawn in a worker, so both work out a glide for themselves, from
// the same clock, and a row and its stream never part.

export interface Spring {
  at: number;
  speed: number;
}
export const still = (at: number): Spring => ({ at, speed: 0 });

/** One step of a critically damped spring: smooth to start and to stop, never past its target, whatever the frame rate. */
export function spring(s: Spring, target: number, seconds: number, stiffness: number): Spring {
  const off = s.at - target;
  const pull = s.speed + stiffness * off;
  const fade = Math.exp(-stiffness * seconds);
  const next = { at: target + (off + pull * seconds) * fade, speed: (s.speed - stiffness * pull * seconds) * fade };
  // as good as there: exactly there, so a row's words rest on whole pixels
  return Math.abs(next.at - target) < 0.02 && Math.abs(next.speed) < 0.02 ? still(target) : next;
}

/** Towards a target that may move, evened out. */
export const near = (v: number, to: number, rate: number, seconds: number): number => to + (v - to) * Math.exp(-rate * seconds);

/** A spring let go of at a moment, and where it's going. */
export interface Glide {
  from: Spring;
  to: number;
  stiffness: number;
  /** When it set out, by `clock`. */
  since: number;
}
/** Milliseconds, the same on the page and in a worker. */
export const clock = (now = performance.now()): number => performance.timeOrigin + now;

export const resting = (at: number): Glide => ({ from: still(at), to: at, stiffness: 1, since: 0 });
export const glideAt = (g: Glide, now: number): Spring =>
  now === Infinity || (g.from.at === g.to && g.from.speed === 0)
    ? still(g.to)
    : spring(g.from, g.to, Math.max(0, now - g.since) / 1000, g.stiffness);
/** On from where it is, to somewhere else. */
export const glideTo = (g: Glide, to: number, stiffness: number, now: number): Glide => ({
  from: glideAt(g, now),
  to,
  stiffness,
  since: now,
});

/**
 * The rest of a glide as a row of places, for the browser to run by itself:
 * each as a part of the whole time, close together while it's quick. None
 * for one that's there.
 */
export function glidePath(g: Glide, now: number): { ms: number; places: { offset: number; at: number }[] } | undefined {
  const at = glideAt(g, now);
  if (at.at === g.to && at.speed === 0) return undefined;
  const stops = [{ ms: 0, at: at.at }];
  for (let ms = 0, s = at; ms < 3000 && !(s.at === g.to && s.speed === 0);) {
    ms += ms < 500 ? 1000 / 60 : 50;
    s = glideAt(g, now + ms);
    stops.push({ ms, at: s.at });
  }
  const long = stops[stops.length - 1]?.ms ?? 0;
  return { ms: long, places: stops.map((s) => ({ offset: s.ms / long, at: s.at })) };
}
