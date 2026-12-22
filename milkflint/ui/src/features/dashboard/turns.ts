// Home's widgets take a new reading in turns, one a frame. All of them at
// once is one long piece of work on a phone, every two seconds: long enough
// to stop the page while it's scrolled, and anything on it that moves. A
// screenful in turn is there in a quarter of a second, each part of it done
// between two frames. In the page's order, so what's at the top comes first.
//
// Most of Home is below the fold, and what nobody can see needn't be drawn
// every two seconds: a widget well out of sight takes a reading only now and
// then (so finding a word on the page, or having it read out, never meets old
// figures), and the newest one as it's about to be scrolled into view.
import { type RefCallback, useCallback, useEffect, useRef, useState } from 'react';

const waiting = new Set<() => void>();
let asked = false;

function next(): void {
  asked = false;
  const [first] = waiting;
  if (first === undefined) return;
  waiting.delete(first);
  ask();
  first();
}
function ask(): void {
  if (asked || waiting.size === 0) return;
  asked = true;
  // (none comes while the tab is hidden: they wait, for the newest reading there is by then)
  requestAnimationFrame(next);
}

/** Runs it once its turn comes, after those that asked before; call what it returns if it needn't any more. */
export function inTurn(run: () => void): () => void {
  waiting.add(run);
  ask();
  return () => {
    waiting.delete(run);
  };
}

/** This near the window, in its heights, a widget is about to be seen. */
const NEAR = 0.25;
/** Out of sight, it takes a reading no oftener than this: under the ten seconds the traffic map counts over (figures.ts). */
export const FAR_MS = 7000;

const watched = new WeakMap<Element, (near: boolean) => void>();
let sight: IntersectionObserver | undefined;

/** Says whether the element is on the screen or about to be, now and whenever that changes, until what it returns is called. */
function watch(el: Element, say: (near: boolean) => void): () => void {
  sight ??= new IntersectionObserver(
    (entries) => {
      for (const { target, isIntersecting } of entries) watched.get(target)?.(isIntersecting);
    },
    { rootMargin: `${String(100 * NEAR)}% 0px` },
  );
  watched.set(el, say);
  sight.observe(el);
  return () => {
    watched.delete(el);
    sight?.unobserve(el);
  };
}

/** Whether a widget is on the screen or about to be: `ref` goes on its cell. */
export function useNear(): { ref: RefCallback<Element>; near: boolean } {
  const [near, setNear] = useState(true);
  const ref = useCallback((el: Element | null) => (el === null ? undefined : watch(el, setNear)), []);
  return { ref, near };
}

/** The value as of this widget's last turn: the newest, a moment after it came, or a few seconds after for one that isn't `near`. */
export function useInTurn<T>(value: T, near = true): T {
  const [shown, setShown] = useState(value);
  const taken = useRef(-Infinity);
  useEffect(() => {
    if (!near && performance.now() - taken.current < FAR_MS) return undefined;
    return inTurn(() => {
      taken.current = performance.now();
      setShown(value);
    });
  }, [value, near]);
  return shown;
}
