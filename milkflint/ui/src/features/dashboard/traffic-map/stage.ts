// The traffic map's moving parts, from the page's side: the canvas, which an
// engine in a worker draws on (engine.ts; on the page where a browser can't
// do that), and the devices' rows, ordinary elements over it. A new reading
// is worked out and drawn by the page, and takes it many frames' time on a
// slow device; so nothing that moves here waits for it. The canvas has its
// own thread, and a row's glide is an animation the browser runs by itself.
// The engine works out the same glides for the streams (motion.ts), so a row
// and the stream that ends at it never part.
import { type Engine, mapEngine, type RowNow, sameShape, type Scene, type Start } from './engine';
import { readColours } from './ink';
import { clock, type Glide, glideAt, glidePath, glideTo, resting } from './motion';
import { stoneEdge } from './stone';
import type { Begin, Says } from './worker';

export interface StageRow {
  key: string;
  /** Its middle, in the list. */
  y: number;
  /** Folded away behind "N more". */
  folded: boolean;
}

export interface Stage {
  show: (scene: Scene, rows: readonly StageRow[]) => void;
  /** How far the list is scrolled, px. */
  scroll: (top: number) => void;
  /** The list has stopped scrolling, back at its top: its rows go on from where they were seen. */
  unscroll: () => void;
  /** Where the pointer is over the map, -1 to 1 each way: the ball leans a little towards it. */
  lookAt: (x: number, y: number) => void;
  /** The theme changed: read its colours again. */
  recolour: () => void;
  stop: () => void;
}

const PLACE = 8.5;
const LIGHT = 14;
/** The picture comes in over this long, once there is one. */
const COMES_MS = 250;

interface LiveRow extends RowNow {
  leaving: boolean;
}

/** Which row an element was last put as, and what's moving it. */
interface Put {
  row: RowNow;
  half: number;
  moves: Animation[];
}

/** Runs the map in `host`; `elements` are its rows' elements by key, kept by the card as they come and go. */
export function trafficStage(host: HTMLElement, elements: ReadonlyMap<string, HTMLElement>): Stage {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
  const rows = new Map<string, LiveRow>();
  const puts = new WeakMap<HTMLElement, Put>();
  let scene: Scene | undefined;
  let [scrolled, onScreen, stopped, gaveUp] = [0, true, false, false];

  // ---- who draws ----

  let canvas: HTMLCanvasElement;
  let engine: Engine;
  /** One of its own each time: a canvas that has been handed to a worker can't be had back. */
  function newCanvas(): HTMLCanvasElement {
    const el = document.createElement('canvas');
    el.className = 'absolute inset-0 size-full';
    el.style.opacity = '0';
    host.replaceChildren(el);
    return el;
  }
  const drawn = (): void => {
    canvas.style.opacity = '';
    if (!reduced.matches) canvas.animate([{ opacity: 0 }, { opacity: 1 }], { duration: COMES_MS, easing: 'ease-out' });
  };
  const start = (): Start => ({ colours: readColours(host), edge: stoneEdge(), age: performance.now() / 1000 });

  function onThePage(): Engine {
    canvas = newCanvas();
    return mapEngine(canvas, { ...start(), drawn });
  }

  function inAWorker(): Engine | undefined {
    // (an older browser has neither)
    if (typeof Worker === 'undefined' || !('transferControlToOffscreen' in HTMLCanvasElement.prototype)) return undefined;
    let worker: Worker;
    try {
      worker = new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' });
    } catch {
      return undefined;
    }
    canvas = newCanvas();
    /** It can't be done there after all: the page takes over, from where things are. */
    const giveUp = (): void => {
      worker.terminate();
      if (stopped || gaveUp) return;
      gaveUp = true;
      engine = onThePage();
      tellAll();
    };
    worker.addEventListener('message', ({ data }: MessageEvent<Says>) => {
      if (data === 'drawn') drawn();
      else giveUp();
    });
    worker.addEventListener('error', giveUp);
    const offscreen = canvas.transferControlToOffscreen();
    worker.postMessage({ kind: 'begin', canvas: offscreen, ...start() } satisfies Begin, [offscreen]);
    return {
      tell(what) {
        worker.postMessage(what);
      },
      stop() {
        worker.terminate();
      },
    };
  }

  // ---- the rows ----

  /** Puts a row's element where it's going, and has the browser bring it there from where it is. */
  function put(el: HTMLElement, row: RowNow, half: number, now: number): void {
    const was = puts.get(el);
    if (was?.half === half && was.row.y === row.y && was.row.light === row.light) return;
    for (const a of was?.moves ?? []) a.cancel();
    const place = (y: number): string => `translate3d(0, ${(y - half).toFixed(2)}px, 0)`;
    el.style.transform = place(row.y.to);
    el.style.opacity = String(row.light.to);
    // one on its way in can take the focus already
    el.style.visibility = row.light.to === 0 ? 'hidden' : '';
    const moves: Animation[] = [];
    const move = (g: Glide, as: (at: number) => Keyframe): void => {
      const path = glidePath(g, now);
      if (path === undefined) return;
      const a = el.animate(
        path.places.map(({ offset, at }) => ({ offset, ...as(at) })),
        // (backwards: the frame it starts in may be dated a moment before it)
        { duration: path.ms, fill: 'backwards' },
      );
      a.startTime = now - performance.timeOrigin;
      moves.push(a);
    };
    move(row.y, (y) => ({ transform: place(y) }));
    move(row.light, (light) => ({ opacity: Math.max(0, Math.min(1, light)) }));
    // by itself, as the browser can't run this one with the others off the page's thread: seen until it has gone
    if (row.light.to === 0) move(row.light, () => ({ visibility: 'visible' }));
    puts.set(el, { row: { ...row }, half, moves });
  }

  function putAll(now: number): void {
    if (scene === undefined) return;
    const half = scene.layout.list.row / 2;
    for (const [key, row] of rows) {
      const el = elements.get(key);
      if (el !== undefined) put(el, row, half, now);
    }
  }

  // ---- telling it ----

  function tellScene(): void {
    if (scene === undefined) return;
    // sharp on a dense screen; past twice, nobody sees it and every frame pays for it
    engine.tell({ kind: 'scene', scene, rows, scrolled, ratio: Math.min(2, window.devicePixelRatio) });
  }
  function tellRun(): void {
    engine.tell({ kind: 'run', running: onScreen && !document.hidden, still: reduced.matches });
  }
  function tellAll(): void {
    tellRun();
    tellScene();
  }

  const onReduced = (): void => {
    if (reduced.matches) {
      for (const row of rows.values()) [row.y, row.light] = [resting(row.y.to), resting(row.light.to)];
      putAll(clock());
    }
    tellAll();
  };
  const seen = new IntersectionObserver((entries) => {
    const now = entries.at(-1)?.isIntersecting ?? true;
    if (now === onScreen) return;
    onScreen = now;
    tellRun();
  });

  engine = inAWorker() ?? onThePage();
  tellRun();
  seen.observe(host);
  reduced.addEventListener('change', onReduced);
  document.addEventListener('visibilitychange', tellRun);

  const stage: Stage = {
    show(next, wanted) {
      const [before, now] = [scene, clock()];
      scene = next;
      const placed = new Set<string>();
      for (const { key, y, folded } of wanted) {
        placed.add(key);
        const row = rows.get(key);
        const light = folded ? 0 : 1;
        if (row === undefined) {
          // the first ones are simply there; one that joins later appears in its place
          const from = resting(before === undefined ? light : 0);
          rows.set(key, { y: resting(y), light: glideTo(from, light, LIGHT, now), folded, leaving: false });
          continue;
        }
        if (row.y.to !== y) row.y = glideTo(row.y, y, PLACE, now);
        if (row.light.to !== light) row.light = glideTo(row.light, light, LIGHT, now);
        [row.folded, row.leaving] = [folded, false];
      }
      for (const [key, row] of rows) {
        if (placed.has(key)) continue;
        if (!row.leaving) [row.light, row.leaving] = [glideTo(row.light, 0, LIGHT, now), true];
        else if (glideAt(row.light, now).at < 0.01) rows.delete(key);
      }
      // the map changed shape: rows go straight to their places rather than fly across it
      if (before !== undefined && !sameShape(before.layout, next.layout))
        for (const row of rows.values()) row.y = resting(row.y.to);
      if (reduced.matches) for (const row of rows.values()) [row.y, row.light] = [resting(row.y.to), resting(row.light.to)];
      putAll(now);
      tellScene();
    },
    scroll(top) {
      if (top === scrolled) return;
      scrolled = top;
      engine.tell({ kind: 'scroll', top });
    },
    unscroll() {
      if (scrolled === 0) return;
      const height = scene?.layout.list.height ?? 0;
      const now = clock();
      // one that was out of sight comes from the edge it was beyond
      for (const r of rows.values()) {
        const { at, speed } = glideAt(r.y, now);
        const from = { at: Math.max(0, Math.min(height, at - scrolled)), speed };
        r.y = { from, to: r.y.to, stiffness: PLACE, since: now };
      }
      // the scene that follows says so: told by itself, it could be drawn before the rows' new places are known
      scrolled = 0;
    },
    lookAt(x, y) {
      engine.tell({ kind: 'look', x, y });
    },
    recolour() {
      engine.tell({ kind: 'colours', colours: readColours(host) });
    },
    stop() {
      stopped = true;
      engine.stop();
      seen.disconnect();
      reduced.removeEventListener('change', onReduced);
      document.removeEventListener('visibilitychange', tellRun);
      host.replaceChildren();
    },
  };
  return stage;
}
