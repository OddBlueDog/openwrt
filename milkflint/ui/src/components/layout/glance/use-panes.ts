// The panes MilkGlance opens over its own right half: what's behind each row,
// and, in a card that leaves the figures at its foot in reach, behind each of those.
// With a mouse, resting on a row shows its pane, and a click keeps it there.
// On a phone the same content takes the panel's place (panel.tsx).
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';

const CARDS = ['cpu', 'responsiveness', 'memory', 'temperatures'] as const;
type CardId = (typeof CARDS)[number];
export type PaneId = 'internet' | 'wifi' | 'lines' | 'devices' | 'vpn' | CardId;
export const isCard = (id: PaneId | undefined): id is CardId => CARDS.some((c) => c === id);
interface Open {
  id: PaneId;
  /** clicked: it stays until it's closed */
  pinned: boolean;
}

/** On a row this long, it opens. */
const REST_MS = 50;
/** On its way to the pane the pointer may cross other rows: they wait until it stops there. */
const STOPS_MS = 90;
/** Long enough to come back, after slipping off. */
const LEAVE_MS = 200;
/** Which way the pointer goes, and how fast, from this far apart: a shorter step says nothing. */
const STEP_PX = 5;
/** Faster than this it's only passing (px a ms): with nothing open yet, nothing opens under it. */
const PASSING = 0.5;

const beside = typeof window === 'undefined' ? undefined : window.matchMedia('(min-width: 64rem)');
const watch = (changed: () => void): (() => void) => {
  beside?.addEventListener('change', changed);
  return () => {
    beside?.removeEventListener('change', changed);
  };
};
/** There's room for a pane beside the rows (style.css's wide layout). */
export const useBeside = (): boolean => useSyncExternalStore(watch, () => beside?.matches ?? false);

/** What the pointer is on: a row, by its pane; the pane that's open; or neither. */
type Zone = PaneId | 'pane' | undefined;
const zoneOf = (at: EventTarget | null): Zone => {
  if (!(at instanceof Element)) return undefined;
  if (at.closest('.mf-glance-pane')) return 'pane';
  const row = at.closest<HTMLElement>('.mf-glance [data-pane], .mf-glance [data-pane-of]');
  return (row?.dataset['pane'] ?? row?.dataset['paneOf']) as PaneId | undefined;
};
/** Moving this far right and up takes it to the open pane: a card is above its figure, the rest are to the right. */
const toPane = (id: PaneId, right: number, up: number): boolean =>
  (isCard(id) && up > Math.abs(right) / 2) || ((!isCard(id) || id === 'cpu') && right > Math.abs(up) / 2);

export interface Panes {
  open: Open | undefined;
  /** Opens one to stay. */
  pin: (id: PaneId) => void;
  close: () => void;
}

/**
 * Follows where the pointer is, move by move. Enter and leave events can't be
 * relied on here: when what was under the pointer is redrawn as it leaves, the
 * browser sends none, and the next row never hears that it's its turn.
 */
export function usePanes(active: boolean): Panes {
  // the one under the pointer shows over the one that was clicked, which is back when the pointer leaves
  const [{ over, pinned }, set] = useState<{ over?: PaneId | undefined; pinned?: PaneId | undefined }>({});
  const id = over ?? pinned;
  const follows = useBeside() && active;
  const pointer = useRef<{
    x: number;
    y: number;
    at: number;
    zone: Zone;
    /** closed under the pointer: it doesn't open again before the pointer has been elsewhere */
    shut: boolean;
    timer?: number;
    /** what the timer is for; `to` nothing closes */
    next?: { to: PaneId | undefined } | undefined;
  }>({ x: 0, y: 0, at: 0, zone: undefined, shut: false });

  useEffect(() => {
    if (!follows) return;
    const p = pointer.current;
    const stop = (): void => {
      window.clearTimeout(p.timer);
      p.next = undefined;
    };
    const later = (ms: number, to: PaneId | undefined): void => {
      stop();
      p.next = { to };
      p.timer = window.setTimeout(() => {
        p.next = undefined;
        set((was) => ({ ...was, over: to }));
      }, ms);
    };
    const on = (zone: Zone, hurrying: boolean): void => {
      if (zone !== p.zone) p.shut = false;
      p.zone = zone;
      if (p.shut) return;
      if (zone === 'pane' || zone === id) stop();
      else if (zone !== undefined) {
        if (hurrying || p.next?.to !== zone) later(hurrying && id !== undefined ? STOPS_MS : REST_MS, zone);
      } else if (over === undefined) stop();
      else if (p.next === undefined || p.next.to !== undefined) later(LEAVE_MS, undefined);
    };
    const moved = (e: PointerEvent): void => {
      // a tap is a click: it would open here and close again
      if (e.pointerType === 'touch') return;
      const [right, up] = [e.clientX - p.x, p.y - e.clientY];
      const far = Math.hypot(right, up);
      const hurrying = far >= STEP_PX && (id === undefined ? far / (e.timeStamp - p.at) > PASSING : toPane(id, right, up));
      if (far >= STEP_PX) [p.x, p.y, p.at] = [e.clientX, e.clientY, e.timeStamp];
      on(zoneOf(e.target), hurrying);
    };
    const left = (): void => {
      on(undefined, false);
    };
    document.addEventListener('pointermove', moved);
    document.documentElement.addEventListener('pointerleave', left);
    return () => {
      document.removeEventListener('pointermove', moved);
      document.documentElement.removeEventListener('pointerleave', left);
    };
  }, [follows, id, over]);
  useEffect(() => {
    const p = pointer.current;
    return () => {
      window.clearTimeout(p.timer);
      p.next = undefined;
      // where it went from here on, nobody saw
      p.zone = undefined;
      p.shut = false;
    };
  }, [follows]);

  const now = (next: PaneId | undefined): void => {
    const p = pointer.current;
    window.clearTimeout(p.timer);
    p.next = undefined;
    p.shut = next === undefined;
    set({ pinned: next });
  };
  return {
    open: id === undefined ? undefined : { id, pinned: id === pinned },
    pin: now,
    close: () => {
      now(undefined);
    },
  };
}
