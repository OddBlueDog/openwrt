// TimeChart, the line chart over time every graph draws with (TanStack
// Charts): it takes its box's size, names itself for screen readers, draws a
// path per line run, and hovering shows the time and each line's value; a
// set of ticks in each colour; a plot pinned where `left` says.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterAll, afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { Sparkline } from '@/components/charts/sparkline';
import { TimeChart } from '@/components/charts/time-chart';
import { setThemeId } from '@/lib/theme';
import { DEFAULT_THEME_ID } from '@/theme/themes';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

// the pretend router in place of lib/ubus.ts's call (choosing a theme saves it): see core-rings.test.tsx
vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      const raw = answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

afterEach(cleanup);
afterAll(() => setThemeId(DEFAULT_THEME_ID));

const from = 1_790_000_000;
const pts = (f: (i: number) => number | null): [number, number | null][] =>
  Array.from({ length: 30 }, (_, i) => [from + i * 2, f(i)] as [number, number | null]);

test('a chart of its box, named, with its lines, and a hover that reads each line', async () => {
  await page.viewport(900, 600);
  const screen = await renderWithProviders(
    <div style={{ width: 600 }} className="bg-card p-4">
      <TimeChart
        lines={[
          { label: 'Download', color: 'var(--chart-2)', points: pts((i) => 40 + 30 * Math.sin(i / 3)), area: true },
          { label: 'Upload', color: 'var(--chart-1)', points: pts((i) => (i === 12 ? null : 10 + i)), area: true },
        ]}
        from={from}
        to={from + 58}
        max={100}
        step={2}
        format={(v) => `${String(Math.round(v))} Mbit/s`}
        label="Download and upload"
        xLabels={[
          { t: from, label: '1 min ago' },
          { t: from + 58, label: 'Now' },
        ]}
        className="h-36"
      />
    </div>,
  );
  const chart = screen.getByRole('img', { name: 'Download and upload' });
  await expect.element(chart).toBeVisible();
  const box = chart.element().getBoundingClientRect();
  expect(Math.round(box.width)).toBeGreaterThan(500);
  await userEvent.hover(chart, { position: { x: box.width / 2, y: box.height / 2 } });
  // every line's value at that time, not only the first line's
  await vi.waitFor(() => {
    const card = document.querySelector('.ts-chart-tooltip')?.textContent ?? '';
    expect(card).toMatch(/Download\d+ Mbit\/s/);
    expect(card).toMatch(/Upload\d+ Mbit\/s/);
  });
});

test('hovering puts a dot on each line at that time, which follows a new reading; only what shows is on the page', async () => {
  await page.viewport(900, 600);
  const chart = (add: number) => (
    <div style={{ width: 600 }} className="bg-card p-4">
      <TimeChart
        lines={[
          { label: 'Download', color: 'var(--chart-2)', points: pts((i) => 40 + i + add), area: true },
          { label: 'Upload', color: 'var(--chart-1)', points: pts(() => 10 + add) },
        ]}
        from={from}
        to={from + 58}
        max={100}
        step={2}
        format={String}
        label="Both ways"
        className="h-36"
      />
    </div>
  );
  const screen = await renderWithProviders(chart(0));
  const img = screen.getByRole('img', { name: 'Both ways' });
  await expect.element(img).toBeVisible();
  const all = () => [...img.element().querySelectorAll('circle')];
  const dots = () =>
    all()
      .filter((c) => getComputedStyle(c).visibility === 'visible')
      .map((c) => ({
        x: Number(c.getAttribute('cx')),
        y: Number(c.getAttribute('cy')),
        r: c.getAttribute('r'),
        fill: c.getAttribute('fill'),
      }));
  // where each line's path has its 15th point
  const onLines = () =>
    [...img.element().querySelectorAll('.ts-chart__line path')].map((p) => {
      const [x, y] = (p.getAttribute('d') ?? '').slice(1).split('L')[14]?.split(',') ?? [];
      return { x: Number(x), y: Number(y), r: '4', fill: p.getAttribute('stroke') };
    });
  expect(dots()).toEqual([]);
  const box = img.element().getBoundingClientRect();
  const at = onLines()[0]?.x ?? 0;
  await userEvent.hover(img, { position: { x: at + 1, y: box.height / 2 } });
  await vi.waitFor(() => {
    expect(dots()).toEqual(onLines());
  });
  const before = dots();
  await screen.rerender(chart(20));
  await vi.waitFor(() => {
    expect(dots()).toEqual(onLines());
    expect(dots()[0]?.y).toBeLessThan((before[0]?.y ?? 0) - 5);
  });
  expect(all().length).toBe(2);
  await userEvent.unhover(img);
  await vi.waitFor(() => {
    expect(dots()).toEqual([]);
  });
  expect(all()).toEqual([]);
});

test('a set of ticks along the foot in each colour, and a plot from `left` to the right edge', async () => {
  await renderWithProviders(
    <div style={{ width: 500 }}>
      <TimeChart
        lines={[{ label: 'Ping', color: 'var(--chart-1)', points: pts((i) => i) }]}
        from={from}
        to={from + 58}
        max={40}
        step={2}
        format={String}
        label="Pings"
        marks={[
          { label: 'Mac', color: 'var(--chart-2)', times: [from + 10, from + 20] },
          { label: 'PC', color: 'var(--chart-3)', times: [from + 30] },
        ]}
        left={88}
      />
    </div>,
  );
  await vi.waitFor(() => {
    const ticks = [...document.querySelectorAll('svg[aria-label="Pings"] .ts-chart__link line')];
    expect(ticks.map((t) => t.getAttribute('stroke'))).toEqual(['var(--chart-2)', 'var(--chart-2)', 'var(--chart-3)']);
    const grid = document.querySelector('svg[aria-label="Pings"] .ts-chart__grid line');
    expect(grid?.getAttribute('x1')).toBe('88');
    expect(grid?.getAttribute('x2')).toBe('500');
  });
});

test('a theme that dashes its lines dashes them here, as the attribute TanStack writes', async () => {
  await setThemeId('minimamilk');
  await renderWithProviders(
    <div style={{ width: 400 }}>
      <TimeChart
        lines={[
          { label: 'Download', color: 'var(--chart-1)', points: pts((i) => i) },
          { label: 'Upload', color: 'var(--chart-2)', points: pts((i) => i / 2) },
        ]}
        from={from}
        to={from + 58}
        max={40}
        step={2}
        format={String}
        label="Two lines"
        className="h-24"
      />
    </div>,
  );
  // Minimamilk: series 1 '5 3', series 2 solid
  await vi.waitFor(() => {
    const lines = [...document.querySelectorAll('svg[aria-label="Two lines"] .ts-chart__line path')];
    expect(lines.map((p) => p.getAttribute('stroke-dasharray'))).toEqual(['5 3', null]);
  });
});

test('a sparkline with partial epoch-timestamped samples spans proportionally instead of pinning to 1 px on the right', async () => {
  await setThemeId(DEFAULT_THEME_ID);
  const slots = 60;
  const times = Array.from({ length: 15 }, (_, i) => from + i * 2);
  const values = Array.from({ length: 15 }, (_, i) => 10 + (i % 5) * 8);
  await renderWithProviders(
    <div style={{ width: 400 }} className="bg-card">
      <Sparkline
        values={values}
        max={60}
        slots={slots}
        step={2}
        label="Partial download"
        format={(v) => `${String(v)} Mbit/s`}
        timeOf={(slot) => times[slot - (slots - times.length)]}
        className="h-16 w-full"
      />
    </div>,
  );
  await vi.waitFor(() => {
    const path = document.querySelector<SVGPathElement>('svg[aria-label="Partial download"] .ts-chart__line path');
    expect(path).not.toBeNull();
    const box = path?.getBBox();
    // 14 intervals out of 59 across 400 px ≈ 95 px wide (not a 1 px vertical line on the right edge)
    expect(box?.width ?? 0).toBeGreaterThan(70);
  });
});

test('a sparkline with a single sample draws a visible point instead of an empty chart', async () => {
  await renderWithProviders(
    <div style={{ width: 300 }} className="bg-card">
      <Sparkline
        values={[25]}
        max={50}
        slots={60}
        step={2}
        label="Single reading"
        format={String}
        timeOf={(slot) => (slot === 59 ? from : undefined)}
        className="h-16 w-full"
      />
    </div>,
  );
  await vi.waitFor(() => {
    const circles = document.querySelectorAll('svg[aria-label="Single reading"] circle');
    expect(circles.length).toBeGreaterThan(0);
  });
});

test('an area chart with a gap and out-of-order samples renders separate forward-only segments', async () => {
  await renderWithProviders(
    <div style={{ width: 400 }} className="bg-card">
      <TimeChart
        lines={[
          {
            label: 'Devices',
            color: 'var(--chart-1)',
            area: true,
            points: [
              [from, 4],
              [from + 2, 4],
              [from + 4, 4],
              [from + 16, 5],
              [from + 12, 5],
              [from + 14, 5],
            ],
          },
        ]}
        from={from}
        to={from + 16}
        max={6}
        step={2}
        format={String}
        label="Interrupted devices"
        className="h-24 w-full"
        bare
      />
    </div>,
  );
  await vi.waitFor(() => {
    const areas = [...document.querySelectorAll<SVGPathElement>('svg[aria-label="Interrupted devices"] .ts-chart__area path')];
    // Gap between +4 and +12 (> 2.5 * 2 = 5 s) must split into two clean area segments
    expect(areas.length).toBe(2);
    for (const p of areas) {
      const d = p.getAttribute('d') ?? '';
      const coords = [...d.matchAll(/[ML](-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)/g)].map((m) => Number(m[1]));
      // First half of area polygon is the top edge (strictly non-decreasing x)
      const half = coords.length / 2;
      for (let i = 1; i < half; i++) {
        expect(coords[i]).toBeGreaterThanOrEqual(coords[i - 1] ?? 0);
      }
    }
  });
});
