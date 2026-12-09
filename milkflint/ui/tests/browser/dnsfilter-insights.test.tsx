// The DNS filter page's "What it is doing" card: each part under its own
// heading (the hours' chart, the busiest, the last lookups), the tables 50
// rows at a time with "Show 50 more", the last lookups newest first with
// their times of day, asked for as many as are shown, and a line instead of
// a part whose switch is off. The chart every five minutes over the hours
// counted, its span in its heading and on its axis; a count less than a day
// old: since when, and its few points as dots. From an older router, the
// hours over the day, as before.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { Suspense } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Api from '@/features/dnsfilter/api';
import { Insights } from '@/features/dnsfilter/insights';
import { renderWithProviders } from './render';

const answer: { recent: boolean; asked: number[]; up: number; five: boolean } = vi.hoisted(() => ({
  recent: true,
  asked: [],
  // seconds the front has run
  up: 30 * 3600 + 1200,
  // whether the router gives the five minutes (an older one doesn't)
  five: false,
}));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  // lookups in each hour the front has run (the last day's at most)
  const now = 30 * 3600 + 1200;
  const hour = (number: number) => ({ number, asked: 100, blocked: 10, forwarded: 90, failed: 0, took: [], by_list: [] });
  return {
    ...real,
    loadSettings: (): Promise<Api.DnsFilterData> =>
      Promise.resolve({
        sections: [
          { '.type': 'dnsfilter', '.name': 'dnsfilter', enabled: '1', recent: answer.recent ? '1' : '0' },
          { '.type': 'dnsfilter_list', '.name': 'list_ads', id: 'ads', enabled: '1' },
        ],
        catalog: {
          lists: [
            {
              id: 'ads',
              name: 'Ads list',
              description: '',
              home: '',
              group: 'ads',
              role: 'block',
              rules: 10,
              index_bytes: null,
              on: true,
              last: null,
              left_out_since: null,
            },
          ],
          own: [],
        },
      }),
    getHours: (): Promise<Api.Hours> => {
      const newest = Math.floor(answer.up / 3600);
      const first = Math.max(0, newest - 23);
      const newestFive = Math.floor(answer.up / 300);
      const firstFive = Math.max(0, newestFive - 287);
      const slots = Array.from({ length: newestFive - firstFive + 1 }, (_, i) => ({
        number: firstFive + i,
        asked: 8,
        blocked: 1,
      }));
      return Promise.resolve({
        now: answer.up,
        hours: Array.from({ length: newest - first + 1 }, (_, i) => hour(first + i)),
        bounds_us: [],
        ...(answer.five ? { five_minutes: { now: answer.up, secs: 300, slots } } : {}),
      });
    },
    getTop: (list: Api.TopList): Promise<Api.TopRow[]> =>
      Promise.resolve(
        Array.from({ length: 120 }, (_, i) => ({
          key: `${list}-${String(i)}.example`,
          name: null,
          count: 1000 - i,
          over: 0,
          blocked: 0,
        })),
      ),
    // the front keeps 120: the newest `count` of them
    getLastLookups: (count: number): Promise<Api.LastLookups> => {
      answer.asked.push(count);
      const rows = Array.from({ length: Math.min(count, 120) }, (_, i) => ({
        at: now - i,
        when: 1_800_000_000 - i,
        key: String(i),
        device: 'phone',
        name: `n${String(i)}.example`,
        type: i === 0 ? 65 : 1,
        outcome: i === 0 ? 'blocked' : 'forwarded',
        lists: i === 0 ? ['ads'] : [],
        took_us: 10_663,
      }));
      return Promise.resolve({ rows, kept: 120, more: rows.length < 120 });
    },
  };
});

afterEach(async () => {
  await cleanup();
});

/** The dots a chart draws for `dots` (radius 3.5), not the marks every point has for focus (4). */
const dotsIn = (part: Element): number =>
  [...part.querySelectorAll('svg circle')].filter((c) => c.getAttribute('r') === '3.5').length;

const rowsOf = (label: string): number => document.querySelectorAll(`table[aria-label="${label}"] tbody tr`).length;

test('each part under its heading: the chart, the busiest and the last lookups, 50 rows at a time', async () => {
  answer.recent = true;
  answer.up = 30 * 3600 + 1200;
  answer.five = false;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  for (const heading of ['Lookups and blocked, the last day', 'Busiest', 'The last lookups']) {
    await expect.element(screen.getByRole('heading', { name: heading, exact: true })).toBeVisible();
  }
  await expect.element(screen.getByRole('img', { name: 'Lookups and blocked lookups per hour over the last day' })).toBeVisible();
  // a full day counted: no word on since when
  await expect.element(screen.getByText(/^Counting since/)).not.toBeInTheDocument();
  // the busiest: 50, then 50 more
  const busiest = screen.getByRole('region', { name: 'Busiest' });
  await expect.element(busiest.getByRole('cell', { name: 'blocked-0.example' })).toBeVisible();
  expect(rowsOf('Most blocked')).toBe(50);
  await busiest.getByRole('button', { name: 'Show 50 more' }).click();
  await expect.poll(() => rowsOf('Most blocked')).toBe(100);
  // the last lookups: newest first, its time of day, the type by name, what was done and how long it took
  const last = screen.getByRole('region', { name: 'The last lookups' });
  await expect.element(last.getByRole('cell', { name: 'n0.example' })).toBeVisible();
  expect(rowsOf('The last lookups')).toBe(50);
  const first = document.querySelector('table[aria-label="The last lookups"] tbody tr');
  expect(first?.textContent).toContain('n0.example');
  expect(first?.textContent).toContain('HTTPS');
  expect(first?.textContent).toContain('Blocked by Ads list');
  expect(first?.textContent).toContain('11 ms');
  expect(first?.textContent).toMatch(/\d\d:\d\d:\d\d/);
  // as many asked for as are shown: 50, then 100, then the 20 left
  expect(answer.asked.every((n) => n === 50)).toBe(true);
  await expect.element(last.getByText('Showing 50 of 120.')).toBeVisible();
  await last.getByRole('button', { name: 'Show 50 more' }).click();
  await expect.poll(() => rowsOf('The last lookups')).toBe(100);
  expect(answer.asked.at(-1)).toBe(100);
  const newest = document.querySelector('table[aria-label="The last lookups"] tbody tr');
  expect(newest?.textContent).toContain('n0.example');
  await last.getByRole('button', { name: 'Show 20 more' }).click();
  await expect.poll(() => rowsOf('The last lookups')).toBe(120);
  await expect.element(last.getByRole('button', { name: /^Show \d+ more$/ })).not.toBeInTheDocument();
});

test('the last lookups not kept: a line saying where to turn them on, no table', async () => {
  answer.recent = false;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  const last = screen.getByRole('region', { name: 'The last lookups' });
  await expect.element(last.getByText(/^Keep the last lookups is off\./)).toBeVisible();
  expect(document.querySelector('table[aria-label="The last lookups"]')).toBeNull();
});

test('counting for 42 minutes: the last hour, a point every five minutes, since when, dots', async () => {
  answer.recent = true;
  answer.up = 42 * 60;
  answer.five = true;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  const chart = screen.getByRole('region', { name: 'Lookups and blocked, the last hour' });
  await expect
    .element(chart.getByRole('img', { name: 'Lookups and blocked lookups every five minutes over the last hour' }))
    .toBeVisible();
  await expect.element(chart.getByText('1 hour ago')).toBeVisible();
  await expect.element(chart.getByText('Now', { exact: true })).toBeVisible();
  await expect
    .element(
      chart.getByText(
        /^Counting since \d\d:\d\d (today|yesterday), when the filter last started\. The chart gains a point every five minutes,/,
      ),
    )
    .toBeVisible();
  // the day's totals beside it: the hours'
  await expect.element(chart.getByText('100', { exact: true })).toBeVisible();
  // a dot on each of the few points: nine a line
  await expect.poll(() => dotsIn(chart.element())).toBe(2 * 9);
});

test('counting for five and a half hours: the last 6 hours, no dots', async () => {
  answer.recent = true;
  answer.up = 5.5 * 3600;
  answer.five = true;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  const chart = screen.getByRole('region', { name: 'Lookups and blocked, the last 6 hours' });
  await expect.element(chart.getByText('6 hours ago')).toBeVisible();
  await expect.element(chart.getByText(/^Counting since/)).toBeVisible();
  await expect.element(chart.getByRole('img')).toBeVisible();
  expect(dotsIn(chart.element())).toBe(0);
});

test('a full day counted: the last day, from 24 hours ago, no word on since when', async () => {
  answer.recent = true;
  answer.up = 30 * 3600 + 1200;
  answer.five = true;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  const chart = screen.getByRole('region', { name: 'Lookups and blocked, the last day' });
  await expect
    .element(chart.getByRole('img', { name: 'Lookups and blocked lookups every five minutes over the last day' }))
    .toBeVisible();
  await expect.element(chart.getByText('24 hours ago')).toBeVisible();
  await expect.element(chart.getByText(/^Counting since/)).not.toBeInTheDocument();
});

test('an older router, counting for 42 minutes: the hours over the day, a point each hour, its one hour a dot', async () => {
  answer.recent = true;
  answer.up = 42 * 60;
  answer.five = false;
  const screen = await renderWithProviders(
    <Suspense>
      <Insights />
    </Suspense>,
  );
  const chart = screen.getByRole('region', { name: 'Lookups and blocked, the last day' });
  await expect.element(chart.getByRole('img', { name: 'Lookups and blocked lookups per hour over the last day' })).toBeVisible();
  await expect.element(chart.getByText('24 hours ago')).toBeVisible();
  await expect
    .element(
      chart.getByText(
        /^Counting since \d\d:\d\d (today|yesterday), when the filter last started\. The chart gains a point each hour,/,
      ),
    )
    .toBeVisible();
  // a dot for each line's one point
  await expect.poll(() => dotsIn(chart.element())).toBe(2);
});
