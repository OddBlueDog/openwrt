import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { clockText } from '@/components/charts/time-axis';
import { HomeGrid } from '@/features/dashboard/home-grid';
import type { Size } from '@/features/dashboard/layout';
import { dashboard, live, NOW } from './fixtures';
import { renderWithProviders } from './render';

afterEach(cleanup);

async function draw(size: Size, usage: 'idle' | 'busy' = 'busy') {
  const d = dashboard('busy');
  d.cores = usage === 'idle' ? [0.03, 0.01, 0.03, 0.03] : [0, 0.25, 0.5, 1];
  d.cpu = usage === 'idle' ? 0.025 : 0.4375;
  d.history = d.history.map((s) =>
    s.t === NOW ? { ...s, cpu: d.cpu, cores: d.cores } : { ...s, cpu: 0.02, cores: [0.015, 0.025, 0.01, 0.03] },
  );
  await page.viewport(1024, 700);
  const screen = await renderWithProviders(
    <div style={{ width: '56rem' }}>
      <HomeGrid layout={[{ key: 'cpu', id: 'cpu', size }]} data={{ d, live: live('busy'), ap: false }} />
    </div>,
  );
  const plot = screen.getByRole('img', { name: /CPU use over the last 2 minutes/ });
  await expect.element(plot).toBeVisible();
  await vi.waitFor(() => {
    const paths = [...plot.element().querySelectorAll('.ts-chart__line path')];
    expect(new Set(paths.map((p) => p.getAttribute('stroke'))).size).toBe(5);
  });
  return { screen, plot };
}

const rows = (): string[] =>
  [...document.querySelectorAll('.mf-chart-tooltip .ts-chart-tooltip__row')].map((row) =>
    [...row.children]
      .map((cell) => cell.textContent)
      .filter(Boolean)
      .join(' '),
  );

test('the CPU scale stays at 0–100% even when all cores are nearly idle', async () => {
  const { plot } = await draw({ w: 2, h: 1 }, 'idle');
  for (const label of ['0%', '50%', '100%']) {
    await expect.element(plot.getByText(label, { exact: true })).toBeVisible();
  }
});

test('CPU hover reads the average and every core at the selected time, including zero and full use', async () => {
  const { screen, plot } = await draw({ w: 2, h: 1 });
  await expect.element(screen.getByRole('button', { name: 'Processes' })).toBeVisible();
  await expect.element(screen.getByText(/Load .*1, 5 and 15 min/)).toBeVisible();
  expect(screen.getByRole('list', { name: 'Each core' }).element().querySelectorAll('li')).toHaveLength(4);
  const box = plot.element().getBoundingClientRect();
  const grid = plot.element().querySelector('.ts-chart__grid line')?.getBoundingClientRect();
  if (grid === undefined) throw new Error('Missing CPU chart scale');
  const at = (fraction: number) =>
    userEvent.hover(plot, { position: { x: grid.left - box.left + fraction * grid.width, y: box.height / 2 } });
  await at(29 / 59);
  await vi.waitFor(() => {
    expect(document.querySelector('.mf-chart-tooltip .ts-chart-tooltip__title')?.textContent).toBe(clockText(NOW - 60, true));
    expect(rows()).toEqual(['Core 1 1.5%', 'Core 2 2.5%', 'Core 3 1%', 'Core 4 3%', 'Average 2%']);
  });
  await at(1);
  await vi.waitFor(() => {
    expect(rows()).toEqual(['Core 1 0%', 'Core 2 25%', 'Core 3 50%', 'Core 4 100%', 'Average 43.8%']);
    const tooltip = document.querySelector('.mf-chart-tooltip');
    expect(tooltip?.matches(':popover-open')).toBe(true);
    expect(tooltip?.getBoundingClientRect().bottom).toBeLessThanOrEqual(window.innerHeight);
  });
});

test('the compact CPU tile reads all five series from the keyboard', async () => {
  const { plot } = await draw({ w: 1, h: 1 });
  (plot.element() as SVGSVGElement).focus();
  await userEvent.keyboard('{End}');
  await vi.waitFor(() => {
    expect(rows()).toHaveLength(5);
    expect(rows()).toContain('Average 43.8%');
  });
  await userEvent.keyboard('{ArrowLeft}');
  await vi.waitFor(() => {
    expect(rows()).toContain('Average 2%');
  });
});

test.each([
  { w: 2, h: 1 },
  { w: 1, h: 2 },
  { w: 1, h: 1 },
] as const)('hovering a core highlights its line and dims all the others at $w × $h', async (size) => {
  const { screen, plot } = await draw(size);
  const cores = screen.getByRole('list', { name: 'Each core' }).getByRole('listitem');
  const paths = () => [...plot.element().querySelectorAll('.ts-chart__line path')];
  for (const i of [1, 3]) {
    await userEvent.hover(cores.nth(i));
    await vi.waitFor(() => {
      const lines = paths();
      expect(lines.at(-1)?.getAttribute('stroke')).toBe(`var(--chart-${String(i + 1)})`);
      expect(lines.map((p) => getComputedStyle(p).strokeOpacity)).toEqual(['0.25', '0.25', '0.25', '0.25', '1']);
    });
  }
  await userEvent.hover(plot);
  await vi.waitFor(() => {
    expect(paths().map((p) => getComputedStyle(p).strokeOpacity)).toEqual(['1', '1', '1', '1', '1']);
    expect(rows()).toHaveLength(5);
  });
});
