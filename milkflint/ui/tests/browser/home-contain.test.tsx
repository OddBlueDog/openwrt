// A Home widget never draws over the widget below or beside it, whatever it
// is given to show (Chromium, through Vitest's browser mode). What doesn't
// fit goes (fit.ts), but not everything can: a widget's own box cuts off the
// rest (widget.tsx's WIDGET_ROOT, on the card and on a tile). Drawn here with
// far more than fits: the Smart Queue widget at each of its sizes with a row
// for every CAKE of a router with devices' speed limits (as Home drew them,
// each an "Upload", before it told them apart from the internet line), and a
// card and a tile with a part 2000px tall; a widget sits under each. Nothing
// of the widget may be at a point below its cell or beside it: hit-testing
// follows what's drawn, clip included.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { describe, expect, test } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { CpuIcon } from 'lucide-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { HomeGrid } from '@/features/dashboard/home-grid';
import { type Layout, sizeLabel, type Size } from '@/features/dashboard/layout';
import { Tile } from '@/features/dashboard/tiles';
import type { CakeDirection } from '@/features/dashboard/use-dashboard';
import { Widget } from '@/features/dashboard/widget';
import { WidgetInfoContext } from '@/features/dashboard/widget-info';
import { definition, type HomeData, type WidgetId } from '@/features/dashboard/widgets';
import { dashboard, live } from './fixtures';
import { renderWithProviders } from './render';

const frame = (): Promise<void> =>
  new Promise((resolve) => {
    requestAnimationFrame(() => {
      resolve();
    });
  });

/** What of `cell` is under points just past its foot and its right side (in the gap, and in the next widget). */
function outside(cell: Element): string[] {
  const r = cell.getBoundingClientRect();
  const found = new Set<string>();
  const probe = (x: number, y: number): void => {
    for (const el of document.elementsFromPoint(x, y))
      if (cell.contains(el))
        found.add(
          `${String(Math.round(x - r.left))},${String(Math.round(y - r.top))}: ${el.tagName.toLowerCase()} “${el.textContent.trim().slice(0, 40)}”`,
        );
  };
  for (const f of [0.1, 0.3, 0.5, 0.7, 0.9]) {
    for (const dy of [2, 8, 40, 120]) probe(r.left + f * r.width, r.bottom + dy);
    for (const dx of [2, 8, 40]) probe(r.right + dx, r.top + f * r.height);
  }
  return [...found];
}

/** The widget's own box: inside its cell, and with more in it than it shows (so the check below means something). */
function overfull(cell: Element): void {
  const root = cell.querySelector('[data-widget-root]');
  expect(root).not.toBeNull();
  if (root === null) return;
  const c = cell.getBoundingClientRect();
  const b = root.getBoundingClientRect();
  expect(b.bottom).toBeLessThanOrEqual(c.bottom + 0.5);
  expect(b.right).toBeLessThanOrEqual(c.right + 0.5);
  // (a box that clips has no scrolling area to measure: what's in it, laid out, goes on below it)
  const foot = Math.max(...[...root.querySelectorAll('*')].map((e) => e.getBoundingClientRect().bottom));
  expect(foot).toBeGreaterThan(c.bottom + 40);
}

/** A direction as Home's poll gave it, for each CAKE the router ran. */
const direction = (dev: string, download: boolean): CakeDirection => ({
  dev,
  download,
  rate: 0,
  bandwidth: 1_000_000,
  bytes: 0,
  avgDelayUs: 300,
  peakDelayUs: 900,
  drops: 0,
  ecnMarks: 0,
  flows: 1,
});

/** The reported router's widget: the internet line, then three devices' limits both ways and a network's. */
const EVERY_CAKE: CakeDirection[] = [
  direction('ifb4eth1', true),
  direction('eth1', false),
  ...['aabbcc000001', 'aabbcc000002', 'aabbcc000003'].flatMap((mac) => [
    direction(`sld${mac}`, false),
    direction(`slu${mac}`, false),
  ]),
  direction('br-net1', false),
];

const SQM_SIZES: readonly Size[] = definition('smart-queue').sizes;

describe('a widget with more than fits stays in its cell', () => {
  test.each(SQM_SIZES.map((size) => ({ size, name: sizeLabel(size) })))(
    'Smart Queue, $name, with a row for every CAKE: nothing of it under the widget below or beside it',
    async ({ size }) => {
      const data: HomeData = { d: { ...dashboard('busy'), cake: EVERY_CAKE }, live: live('busy'), ap: false };
      // the widget, and one under it and beside it (Home's four columns)
      const layout: Layout<WidgetId> = [
        { key: 'sqm', id: 'smart-queue', size },
        { key: 'beside', id: 'cpu', size: { w: 1, h: 1 } },
        { key: 'below', id: 'cpu', size: { w: 4, h: 1 } },
      ];
      const screen = await renderWithProviders(
        <TooltipProvider>
          <div style={{ width: '56rem' }}>
            <HomeGrid layout={layout} data={data} />
          </div>
        </TooltipProvider>,
      );
      await frame();
      await frame();
      const cell = screen.container.querySelector('[class*="@container/home"] > div')?.children[0];
      expect(cell).toBeDefined();
      if (cell === undefined) return;
      // a 1×1 tile shows the two directions it finds: it has nothing too many to cut off
      if (size.w > 1 || size.h > 1) overfull(cell);
      expect(outside(cell)).toEqual([]);
      await cleanup();
    },
  );

  /** A cell of Home's size (four columns of 56rem, one row), the widget in it, and a block under it and beside it. */
  async function inCell(widget: ReactElement): Promise<Element> {
    const screen = await renderWithProviders(
      <div style={{ display: 'grid', gridTemplateColumns: '12rem 12rem', gridAutoRows: '15rem', gap: '1rem', width: '25rem' }}>
        <div className="grid min-w-0 grid-rows-[minmax(0,1fr)]" data-testid="cell">
          <WidgetInfoContext.Provider value={{ title: 'Made up', icon: CpuIcon, size: { w: 1, h: 1 } }}>
            {widget}
          </WidgetInfoContext.Provider>
        </div>
        <div className="bg-muted">beside</div>
        <div className="bg-muted">below</div>
      </div>,
    );
    await frame();
    await frame();
    const cell = screen.container.querySelector('[data-testid="cell"]');
    if (cell === null) throw new Error('no cell');
    return cell;
  }

  const TALL = (
    <div className="w-[40rem] shrink-0 bg-chart-1" style={{ height: '2000px' }}>
      a part that never fits
    </div>
  );

  test('a card (every widget but the tiles)', async () => {
    const cell = await inCell(<Widget>{TALL}</Widget>);
    overfull(cell);
    expect(outside(cell)).toEqual([]);
    await cleanup();
  });

  test('a tile', async () => {
    const cell = await inCell(<Tile route="sqm" tone="success" value="On" lines={['one line']} graphic={TALL} times={[]} />);
    overfull(cell);
    expect(outside(cell)).toEqual([]);
    await cleanup();
  });
});
