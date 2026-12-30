// The menu's logo in December: a snowman and a little snow in the stone, by
// the router's date, everywhere the shell draws it, and nothing else about it
// different.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cdp, page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { AppShell } from '@/components/layout/app-shell';
import { syncThemes } from '@/lib/theme';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const HOUR = 3600;
// what the router's clock says: its wall clock (as system info gives it) and its time zone; undefined: no answer yet
const router = vi.hoisted(() => ({ local: undefined as string | undefined, zone: 0, reads: 0, theme: null as string | null }));
vi.mock('@/lib/ubus', async (importOriginal) => ({
  ...(await importOriginal<typeof Ubus>()),
  call: (object: string, method: string) => {
    const seconds = Date.parse(`${router.local ?? ''}Z`) / 1000;
    if (object === 'system' && method === 'board')
      return Promise.resolve({ hostname: 'hallway', release: { distribution: 'MilkFlint' } });
    if (object === 'system' && method === 'info') {
      router.reads++;
      return router.local === undefined ? new Promise(() => undefined) : Promise.resolve({ localtime: seconds });
    }
    if (object === 'milkflint.themes') return Promise.resolve({ theme: router.theme, custom: [] });
    if (object === 'luci' && method === 'getUnixtime') return Promise.resolve({ result: seconds - router.zone });
    return Promise.reject(new Error('No such method'));
  },
}));

async function reducedMotion(value: 'reduce' | ''): Promise<void> {
  await (cdp() as { send: (method: string, params: unknown) => Promise<unknown> }).send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-reduced-motion', value }],
  });
}

beforeEach(async () => {
  router.local = undefined;
  router.zone = 0;
  router.reads = 0;
  await page.viewport(1400, 1000);
});

afterEach(async () => {
  await cleanup();
  router.theme = null;
  await syncThemes();
  vi.useRealTimers();
  await reducedMotion('');
});

function Shell(): ReactElement {
  return (
    <AppShell route="dashboard" title="Home">
      <p>The page</p>
    </AppShell>
  );
}

const snowmen = (): HTMLElement[] =>
  [...document.querySelectorAll<HTMLElement>('[data-slot="snowman"]')].filter((el) => el.getClientRects().length > 0);
const logo = (): DOMRect => {
  const svg = document.querySelector('aside [data-slot="glance-trigger"] svg');
  if (svg === null) throw new Error('no logo');
  return svg.getBoundingClientRect();
};
/** The board's answer is in (the hostname shows), and so is the clock's. */
async function drawn(screen: Awaited<ReturnType<typeof renderWithProviders>>): Promise<void> {
  await expect.element(screen.getByRole('link', { name: 'MilkFlint hallway' })).toBeVisible();
  await expect.poll(() => screen.client.isFetching()).toBe(router.local === undefined ? 1 : 0);
}

test('in season there’s a snowman, and the Home link, MilkGlance button and mark stay put', async () => {
  router.local = '2026-12-20T12:00:00';
  const before = await renderWithProviders(<Shell />);
  await drawn(before);
  expect(snowmen()).toHaveLength(0);
  const plain = { box: logo().toJSON() as unknown, tree: before.getByRole('link', { name: 'MilkFlint hallway' }).element() };
  const name = plain.tree.textContent;
  await cleanup();

  router.local = '2026-12-25T12:00:00';
  const screen = await renderWithProviders(<Shell />);
  await drawn(screen);
  await expect.poll(() => snowmen().length).toBe(1);
  const link = screen.getByRole('link', { name: 'MilkFlint hallway', exact: true });
  expect(link.element().textContent).toBe(name);
  expect(logo().toJSON()).toEqual(plain.box);
  // hidden from a screen reader with the rest of the drawing
  expect(snowmen()[0]?.closest('svg')?.getAttribute('aria-hidden')).toBe('true');
  // everything is inside the stone: clipped with the milk
  expect(snowmen()[0]?.parentElement?.getAttribute('clip-path')).toMatch(/^url\(#/);
  expect(document.querySelector('aside [data-slot="snowfall"]')?.parentElement).toBe(snowmen()[0]?.parentElement);
});

test('until the router’s date is known, the usual logo', async () => {
  const screen = await renderWithProviders(<Shell />);
  await drawn(screen);
  expect(snowmen()).toHaveLength(0);
  expect(document.querySelector('[data-slot="snowfall"]')).toBeNull();
});

test('the router’s day decides, whatever day it is in UTC', async () => {
  // half past midnight on 21 December, 14 hours ahead: still 20 December in UTC
  router.local = '2026-12-21T00:30:00';
  router.zone = 14 * HOUR;
  await drawn(await renderWithProviders(<Shell />));
  await expect.poll(() => snowmen().length).toBe(1);
  await cleanup();
  // late on 20 December, 11 hours behind: 21 December in UTC
  router.local = '2026-12-20T23:30:00';
  router.zone = -11 * HOUR;
  await drawn(await renderWithProviders(<Shell />));
  expect(snowmen()).toHaveLength(0);
});

test('a tab left open follows the date, and a clock put right later: read again every ten minutes', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
  const minutes = (n: number): Promise<unknown> => vi.advanceTimersByTimeAsync(n * 60_000);
  router.local = '2026-12-20T23:50:00';
  const shown = renderWithProviders(<Shell />);
  await minutes(1);
  await shown;
  expect(router.reads).toBe(1);
  expect(snowmen()).toHaveLength(0);
  router.local = '2026-12-21T00:00:00';
  await minutes(8);
  expect(router.reads).toBe(1);
  await minutes(1);
  expect(router.reads).toBe(2);
  await vi.waitFor(() => {
    expect(snowmen()).toHaveLength(1);
  });
  // it had started with an old date, before the internet gave it the right one
  router.local = '2027-06-15T12:00:00';
  await minutes(10);
  expect(router.reads).toBe(3);
  await vi.waitFor(() => {
    expect(snowmen()).toHaveLength(0);
  });
});

test('the snow disappears at the router’s midnight on 27 December, even between regular reads', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
  router.local = '2026-12-26T23:59:00';
  router.zone = -11 * HOUR;
  const shown = renderWithProviders(<Shell />);
  await vi.advanceTimersByTimeAsync(59_000);
  await shown;
  expect(snowmen()).toHaveLength(1);
  router.local = '2026-12-27T00:00:00';
  await vi.advanceTimersByTimeAsync(1_000);
  await vi.waitFor(() => {
    expect(snowmen()).toHaveLength(0);
  });
});

test('the phone’s bar and its drawer have it too', async () => {
  router.local = '2026-12-25T12:00:00';
  await page.viewport(390, 800);
  const screen = await renderWithProviders(<Shell />);
  await expect.poll(() => snowmen().length).toBe(1);
  expect(snowmen()[0]?.closest('header')).not.toBeNull();
  await screen.getByRole('button', { name: 'Open menu' }).click();
  await expect.poll(() => snowmen().filter((el) => el.closest('[role="dialog"]') !== null).length).toBe(1);
});

test.each(['moss', 'minimamilk'])('and so does %s’s bar along the top', async (theme) => {
  router.local = '2026-12-25T12:00:00';
  router.theme = theme;
  await syncThemes();
  await renderWithProviders(<Shell />);
  await expect.poll(() => snowmen().length).toBe(1);
  expect(document.querySelector('aside')).toBeNull();
  expect(snowmen()[0]?.closest('header[data-slot="sidebar"]')).not.toBeNull();
});

test('the milk settles to be his snow, with the flakes behind it and him', async () => {
  router.local = '2026-12-25T12:00:00';
  await drawn(await renderWithProviders(<Shell />));
  await expect.poll(() => snowmen().length).toBe(1);
  const [snowfall, milk, snowman, ...others] = snowmen()[0]?.parentElement?.children ?? [];
  expect(others).toHaveLength(0);
  expect([snowfall, snowman].map((el) => el?.getAttribute('data-slot'))).toEqual(['snowfall', 'snowman']);
  await expect.poll(() => milk !== undefined && getComputedStyle(milk).translate).toBe('0px 11px');
});

test('the snow falls, and under reduced motion nothing moves', async () => {
  router.local = '2026-12-25T12:00:00';
  const flakes = (): number[] =>
    [...document.querySelectorAll('aside [data-slot="snowfall"] circle')].map((el) => el.getBoundingClientRect().y);
  const running = (): Animation[] =>
    (document.querySelector('aside [data-slot="glance-trigger"] svg')?.getAnimations({ subtree: true }) ?? []).filter(
      (a) => a.playState === 'running',
    );

  await drawn(await renderWithProviders(<Shell />));
  await expect.poll(() => snowmen().length).toBe(1);
  const start = flakes();
  expect(start.length).toBeGreaterThan(3);
  await expect.poll(() => flakes().every((y, i) => y !== start[i])).toBe(true);
  // one animation to an element: Chromium leaves one out of the picture when an SVG element has two
  for (const el of document.querySelectorAll('aside [data-slot="snowfall"] *'))
    expect(el.getAnimations().length).toBeLessThanOrEqual(1);
  await cleanup();

  await reducedMotion('reduce');
  await drawn(await renderWithProviders(<Shell />));
  await expect.poll(() => snowmen().length).toBe(1);
  await expect.poll(running).toHaveLength(0);
  const still = flakes();
  await new Promise((r) => setTimeout(r, 300));
  expect(flakes()).toEqual(still);
});
