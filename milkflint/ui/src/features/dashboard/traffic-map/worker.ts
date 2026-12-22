// The traffic map's own thread (stage.ts starts it): the engine on a canvas
// the page has handed over, so nothing the page does holds up a frame.
import { type Engine, mapEngine, type Start, type Told } from './engine';

/** The first message; the rest are the engine's own. */
export interface Begin extends Start {
  kind: 'begin';
  canvas: OffscreenCanvas;
}
/** What it says back: there's a picture, or this browser can't draw one here. */
export type Says = 'drawn' | 'cannot';

/** Everything the map is drawn with works in a worker here. The ball's shader needs WebGL, which some browsers have only on the page. */
function able(): boolean {
  if (typeof requestAnimationFrame !== 'function') return false;
  const g = new OffscreenCanvas(1, 1).getContext('webgl');
  // given back at once: a browser has only so many
  g?.getExtension('WEBGL_lose_context')?.loseContext();
  return g !== null;
}

const say = (what: Says): void => {
  postMessage(what);
};
let engine: Engine | undefined;
addEventListener('message', ({ data }: MessageEvent<Begin | Told>) => {
  if (data.kind !== 'begin') {
    engine?.tell(data);
    return;
  }
  if (!able()) {
    say('cannot');
    return;
  }
  engine = mapEngine(data.canvas, {
    ...data,
    drawn: () => {
      say('drawn');
    },
  });
});
