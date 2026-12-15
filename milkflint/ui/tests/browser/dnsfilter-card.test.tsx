// Home's Filtered Milk (DNS filter) tile: off, a way to turn it on; on, the share of the
// day's lookups it blocked, from its hourly counters. And the filter page's
// status card: the memory it uses now, when the router says, the last
// update with its day, and a round of updates under way, then what it
// changed read again once it ends.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { DnsFilterCard } from '@/features/dashboard/security-cards';
import type * as Api from '@/features/dnsfilter/api';
import { whenText } from '@/features/dnsfilter/model';
import { StatusCard } from '@/features/dnsfilter/page';
import { renderWithProviders } from './render';

const answer: { enabled: boolean } = vi.hoisted(() => ({ enabled: false }));

vi.mock('@/features/dnsfilter/api', async (importOriginal) => {
  const real = await importOriginal<typeof Api>();
  const hour = (asked: number, blocked: number) => ({
    number: 0,
    asked,
    blocked,
    forwarded: asked - blocked,
    failed: 0,
    took: [],
    by_list: [],
  });
  return {
    ...real,
    getStatus: (): Promise<Api.DnsFilterStatus> =>
      Promise.resolve({
        installed: true,
        enabled: answer.enabled,
        mode: 'block',
        fallback: 'open',
        state: { state: answer.enabled ? 'filtering' : 'off', redirect: answer.enabled, index: null, ends: 0 },
        front: { uptime: 60, index: 'ab', entries: 10, lists: 2, asked: 0, blocked: 0, paused: 0, quarantined: null },
        update: null,
        adguardhome: false,
        access_point: false,
        memory: { lists: 2, unknown: 0, needed_kb: 9000, available_kb: 500_000, reserve_kb: 50_000, ok: true },
      }),
    getHours: (): Promise<Api.Hours> => Promise.resolve({ now: 7200, hours: [hour(300, 30), hour(100, 10)], bounds_us: [] }),
  };
});

afterEach(async () => {
  await cleanup();
});

test('off: what it does, and a way to turn it on', async () => {
  answer.enabled = false;
  const screen = await renderWithProviders(<DnsFilterCard />);
  await expect.element(screen.getByText('Turn on Filtered Milk')).toBeVisible();
});

test('on: the share of the day’s lookups it blocked', async () => {
  answer.enabled = true;
  const screen = await renderWithProviders(<DnsFilterCard />);
  await expect.element(screen.getByText('10.0 %')).toBeVisible();
  await expect.element(screen.getByText('40 of 400')).toBeVisible();
});

const filtering = (using: Api.DnsFilterStatus['using']): Api.DnsFilterStatus => ({
  installed: true,
  enabled: true,
  mode: 'block',
  fallback: 'open',
  state: { state: 'filtering', redirect: true, index: 'ab', ends: 0 },
  front: { uptime: 60, index: 'ab', entries: 10, lists: 2, asked: 0, blocked: 0, paused: 0, quarantined: null },
  update: null,
  adguardhome: false,
  access_point: false,
  memory: { lists: 2, unknown: 0, needed_kb: 9000, available_kb: 500_000, reserve_kb: 50_000, ok: true },
  using,
});

test('the page’s status card: the memory it uses now', async () => {
  const screen = await renderWithProviders(
    <StatusCard status={filtering({ index_kb: 8806, kept_kb: 3482, programs_kb: 4500 })} />,
  );
  await expect
    .element(
      screen.getByText(
        'Using about 16 MB of memory: 8.6 MB for the lists in use, 3.4 MB for the ones before them, kept in case the new ones fail, and 4.4 MB for the filter’s programs.',
      ),
    )
    .toBeVisible();
});

test('the page’s status card: no memory line while it isn’t known', async () => {
  // not running, then an older router that doesn't send it
  for (const using of [null, undefined]) {
    const screen = await renderWithProviders(<StatusCard status={filtering(using)} />);
    await expect.element(screen.getByText('Filtering', { exact: true })).toBeVisible();
    await expect.element(screen.getByText(/^Using about/)).not.toBeInTheDocument();
    await cleanup();
  }
});

test('the page’s status card: the last update with its day, so one days old says so', async () => {
  const at = new Date(2026, 11, 2, 4, 17).getTime() / 1000;
  const update = { at, why: 'scheduled', result: 'swapped' };
  const screen = await renderWithProviders(<StatusCard status={{ ...filtering(null), update }} />);
  const line = screen.getByText(/Last update on /);
  await expect.element(line).toBeVisible();
  expect(line.element().textContent).toContain(`Last update on ${whenText(at)}: new lists in use.`);
  // the day in this browser's way (2 Dec, Dec 2), then the time
  expect(whenText(at)).toMatch(/(^|\D)2\D.*at 04:17$/);
});

const UPDATE = { name: /Update the lists now/ };

test('the page’s status card: a round under way, by its stage, and no second one asked meanwhile', async () => {
  const stages = [
    { stage: 'fetching', fetched: 3, says: 'Updating the lists: fetching them (3 of 9)…' },
    { stage: 'building', fetched: 9, says: 'Updating the lists: building the new index…' },
    { stage: 'loading', fetched: 9, says: 'Updating the lists: putting it in use…' },
  ];
  for (const { stage, fetched, says } of stages) {
    const status = { ...filtering(null), updating: { since: 1_765_300_000, why: 'now', stage, fetched, lists: 9 } };
    const screen = await renderWithProviders(<StatusCard status={status} />);
    await expect.element(screen.getByRole('status').getByText(says)).toBeVisible();
    await expect.element(screen.getByRole('button', UPDATE)).toBeDisabled();
    await cleanup();
  }
});

test('the page’s status card: none under way, or an older router: as before', async () => {
  for (const updating of [null, undefined]) {
    const screen = await renderWithProviders(<StatusCard status={{ ...filtering(null), updating }} />);
    await expect.element(screen.getByRole('button', UPDATE)).toBeEnabled();
    await expect.element(screen.getByText(/^Updating the lists/)).not.toBeInTheDocument();
    await cleanup();
  }
});

test('the page’s status card: once a round ends, the lists’ results are read again', async () => {
  const round = { since: 1_765_300_000, why: 'now', stage: 'building', fetched: 3, lists: 3 };
  const screen = await renderWithProviders(<StatusCard status={{ ...filtering(null), updating: round }} />);
  const invalidate = vi.spyOn(screen.client, 'invalidateQueries');
  // still under way, at another stage: nothing read again
  await screen.rerender(<StatusCard status={{ ...filtering(null), updating: { ...round, stage: 'loading' } }} />);
  await expect.element(screen.getByText('Updating the lists: putting it in use…')).toBeVisible();
  expect(invalidate).not.toHaveBeenCalled();
  // ended: the lists' results and sizes, once
  await screen.rerender(<StatusCard status={{ ...filtering(null), updating: null }} />);
  await expect.element(screen.getByRole('button', UPDATE)).toBeEnabled();
  expect(invalidate).toHaveBeenCalledTimes(1);
  expect(invalidate).toHaveBeenCalledWith({ queryKey: ['dnsfilter', 'settings'] });
  // the next read, still none: not again
  await screen.rerender(<StatusCard status={{ ...filtering(null), updating: null }} />);
  expect(invalidate).toHaveBeenCalledTimes(1);
});

test('the page’s status card: an older router never reads the lists again for a round', async () => {
  const screen = await renderWithProviders(<StatusCard status={filtering(null)} />);
  const invalidate = vi.spyOn(screen.client, 'invalidateQueries');
  await screen.rerender(<StatusCard status={filtering(null)} />);
  await expect.element(screen.getByRole('button', UPDATE)).toBeEnabled();
  expect(invalidate).not.toHaveBeenCalled();
});

test('an index change between polls refreshes the current verdict and list data once', async () => {
  const status = filtering(null);
  if (status.front === null) throw new Error('Expected an active front');
  const screen = await renderWithProviders(<StatusCard status={status} />);
  const invalidate = vi.spyOn(screen.client, 'invalidateQueries');
  const next = { ...status, front: { ...status.front, index: 'cd' } };
  await screen.rerender(<StatusCard status={next} />);
  expect(invalidate).toHaveBeenCalledWith({ queryKey: ['dnsfilter', 'check'] });
  expect(invalidate).toHaveBeenCalledWith({ queryKey: ['dnsfilter', 'settings'] });
  await screen.rerender(<StatusCard status={next} />);
  expect(invalidate).toHaveBeenCalledTimes(2);
});
