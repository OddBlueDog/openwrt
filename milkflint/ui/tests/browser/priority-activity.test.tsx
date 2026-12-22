import 'virtual:milkflint-themes.css';
import '@/styles.css';
import type { ReactElement } from 'react';
import { afterEach, expect, test, vi } from 'vitest';
import { focusManager } from '@tanstack/react-query';
import { page, userEvent } from 'vitest/browser';
import { hookQueries } from '@/hooks/queries';
import * as api from '@/features/priorities/api';
import { priorityData } from '@/features/priorities/model';
import { PrioritiesPage } from '@/features/priorities/page';
import { priorityQueries } from '@/features/priorities/queries';
import type { CakeQdisc } from '@/lib/api/stats';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { SqmPage } from '@/features/sqm/page';
import * as sqmApi from '@/features/sqm/api';
import { newRule } from '@/features/priorities/priority-presets';
import { section } from '../uci-fixture';
import { renderWithProviders } from './render';

vi.mock('@/features/sqm/api', { spy: true });
vi.mock('@/features/priorities/api', { spy: true });
afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
  focusManager.setFocused(undefined);
  document.documentElement.removeAttribute('data-theme');
  document.documentElement.removeAttribute('data-darkmode');
  await page.viewport(1400, 1000);
});

function cake(i: number, download: boolean): CakeQdisc {
  return {
    kind: 'cake',
    dev: download ? 'ifb4eth1' : 'eth1',
    handle: '1:',
    root: true,
    options: { bandwidth: download ? 100000000 : 7500000, diffserv: download ? 'diffserv4' : 'besteffort', wash: download },
    bytes: i * (download ? 225000000 : 25000),
    tins: Array.from({ length: download ? 4 : 1 }, (_, n) => ({
      sent_bytes: n === 2 ? i * 12300000 : 0,
      backlog_bytes: 0,
      avg_delay_us: 800,
      peak_delay_us: 2600,
      drops: i,
      ack_drops: 0,
      ecn_mark: i * 2,
      target_us: 5000,
    })),
  };
}

async function draw(count: number, covered = false, Page: () => ReactElement | null = PrioritiesPage) {
  const rules = Array.from({ length: count }, (_, i) => ({
    ...newRule('192.168.1.' + String((covered ? 0 : i) + 10)),
    name: 'TV ' + String(i),
    priority: 'video' as const,
    ports: '443',
    protocol: 'tcp' as const,
  }));
  const data = priorityData({
    sqm: [
      section('queue', 'wan', {
        enabled: '1',
        interface: 'eth1',
        download: '800000',
        upload: '60000',
        qdisc: 'cake',
        script: 'layer_cake.qos',
        iqdisc_opts: 'diffserv4 wash',
        eqdisc_opts: 'diffserv4',
        squash_ingress: '0',
      }),
    ],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [
      section('cake', 'cake', { dscp_restore: '1' }),
      section('priorities', 'priorities', {
        enabled: '1',
        automatic: count === 0 ? '1' : '0',
        custom: count === 0 ? '0' : '1',
        rules: JSON.stringify(rules),
      }),
    ],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth1'],
  });
  vi.mocked(api.loadPriorities).mockResolvedValue(data);
  vi.mocked(sqmApi.loadSqm).mockResolvedValue(data.sqm);
  const batches: string[][] = [];
  const replies: Record<string, unknown> = {
    get: { values: {} },
    getHostHints: {},
    neighbors: { neighbors: [] },
    pipeline: {
      cpu: [],
      rings: [],
      tx: { irq: null, thread: null },
      eth_threads: [],
      wifi: { irqs: [], threads: [] },
      rps: [],
      rss: null,
    },
    sqm_status: { qdiscs: [] },
    priorities: { hits: Object.fromEntries(rules.map((_, i) => ['rule_' + String(i), 0])) },
  };
  // From the first tick on the test gives the readings. A poll answered on a
  // slow run would put an empty one over them: they're held until poll().
  let ticking = false;
  const held: (() => void)[] = [];
  const live = ['sqm_status', 'priorities', 'pipeline'];
  vi.spyOn(globalThis, 'fetch').mockImplementation((_url, init) => {
    const calls = JSON.parse(typeof init?.body === 'string' ? init.body : '[]') as {
      id: number;
      params: [string, string, string];
    }[];
    const answer = () => {
      batches.push(calls.map((c) => c.params[2]));
      return Response.json(calls.map((c) => ({ jsonrpc: '2.0', id: c.id, result: [0, replies[c.params[2]] ?? {}] })));
    };
    if (ticking && calls.every((c) => live.includes(c.params[2])))
      return new Promise((resolve) => {
        held.push(() => {
          resolve(answer());
        });
      });
    return Promise.resolve(answer());
  });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <Page />
    </TooltipProvider>,
    { path: Page === SqmPage ? '/sqm' : '/priorities' },
  );
  await expect.element(screen.getByRole('heading', { level: 1 })).toBeVisible();
  // Smart Queue's page has the CPUs and rings with the queues.
  const network = (Page === SqmPage ? hookQueries.networkSample : hookQueries.queueSample)(2000).queryKey;
  const priorities = priorityQueries.status().queryKey;
  await vi.waitFor(() => {
    expect(screen.client.getQueryData(network)).toBeDefined();
  });
  const origin = performance.now() + 10000;
  const tick = async (i: number, generation = 'one', ok = true) => {
    ticking = true;
    const at = i * 2500 + origin;
    screen.client.setQueryData(network, (last: object | undefined) => ({
      ...last,
      at,
      queuesOk: ok,
      qdiscs: [cake(i, true), cake(i, false)],
    }));
    screen.client.setQueryData(priorities, {
      at: at + 125,
      generation,
      classifier_state: 'active',
      counters_ok: true,
      dscp_restore: true,
      dscp_learn: true,
      devices: [],
      total: 0,
      more: 0,
      hits: { rule_0: 0, rule_1: i * 160 },
      bytes: { rule_0: 0, rule_1: i * 12000 },
    });
    await new Promise<void>((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          resolve();
        });
      });
    });
  };
  const poll = () => {
    ticking = false;
    for (const go of held.splice(0)) go();
  };
  return { screen, batches, replies, data, tick, poll };
}

test('64 rules share the existing two-second reads', async () => {
  const { batches, screen } = await draw(64);
  await screen.getByRole('tab', { name: 'Priority activity' }).click();
  await vi.waitFor(
    () => {
      expect(batches.flat().filter((x) => x === 'priorities')).toHaveLength(2);
    },
    { timeout: 3500 },
  );
  await vi.waitFor(() => {
    expect(batches.flat().filter((x) => x === 'sqm_status')).toHaveLength(2);
  });
  expect(batches.filter((batch) => batch.includes('sqm_status') || batch.includes('priorities'))).toHaveLength(3);
  for (const method of ['sqm_status', 'priorities']) expect(batches.flat().filter((x) => x === method)).toHaveLength(2);
  // The walk over the router's threads and interrupts belongs to Smart Queue's page.
  expect(batches.flat()).not.toContain('pipeline');
});

test('class table, charts and single-class fallback fit small and large themes', async () => {
  const { screen, tick } = await draw(2);
  await tick(0);
  await tick(1);
  await screen.getByRole('tab', { name: 'Priority activity' }).click();
  const table = screen.getByRole('table', { name: /Class arrivals/ });
  const video = table.getByRole('button', { name: 'Video' });
  await video.click();
  await expect.element(screen.getByText('Download · Video', { exact: true })).toBeVisible();
  await expect.element(table.getByText('39.4 Mbit/s')).toBeVisible();
  await expect.element(table.getByText('0.8 ms')).toBeVisible();
  for (const [width, theme, dark] of [
    [320, 'minimamilk', 'false'],
    [375, 'honey-milk', 'true'],
    [768, 'minimamilk', 'true'],
    [1280, 'honey-milk', 'false'],
  ] as const) {
    document.documentElement.setAttribute('data-theme', theme);
    document.documentElement.setAttribute('data-darkmode', dark);
    await page.viewport(width, 900);
    expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(width);
    expect(table.element().scrollWidth).toBeLessThanOrEqual(table.element().clientWidth + 1);
  }
  await screen.getByRole('button', { name: 'Only this class' }).click();
  await screen.getByRole('radio', { name: 'Upload', exact: true }).click();
  await expect.element(screen.getByText(/Upload · Single class/).first()).toBeVisible();
  await expect.element(screen.getByText(/Line use ·/)).toBeVisible();
  await screen.getByRole('tab', { name: 'Priority map' }).click();
  expect(screen.getByText(/Line use ·/).query()).toBeNull();
  await screen.getByRole('tab', { name: 'Priority activity' }).click();
  await expect.element(screen.getByRole('radio', { name: 'Upload', exact: true })).toHaveAttribute('aria-checked', 'true');
  await screen.getByRole('radio', { name: 'Download', exact: true }).click();
  await expect.element(video).toHaveAttribute('aria-pressed', 'true');
  await expect.element(screen.getByRole('button', { name: 'Show all classes' })).toHaveAttribute('aria-pressed', 'true');
  await screen.getByRole('button', { name: 'View download queues' }).click();
  // the queues themselves are on Smart Queue's page
  await vi.waitFor(() => {
    expect(window.location.hash).toBe('#/sqm/queues/Download');
  });
});

test('Smart Queue’s page does no priority work, and a link to a queue opens and focuses it', async () => {
  const { screen, tick, batches } = await draw(2, false, SqmPage);
  await tick(0);
  await tick(1);
  await expect.element(screen.getByText(/Queues and processors/).first()).toBeVisible();
  expect(batches.flat()).toContain('pipeline');
  expect(batches.flat()).not.toContain('priorities');
  expect(vi.mocked(api.getPriorityMaps)).not.toHaveBeenCalled();
  await expect.element(screen.getByText(/Traffic priorities is on/)).toBeVisible();
  await expect
    .element(screen.getByRole('link', { name: 'Traffic priorities' }).last())
    .toHaveAttribute('href', expect.stringMatching(/#\/priorities$/));
  window.location.hash = '#/sqm/queues/Download';
  await expect.element(screen.getByRole('region', { name: 'Download queues' })).toHaveFocus();
});

test('silent rule with shared Video, keyboard return, passive watch, clipboard fallback and hidden interruption', async () => {
  await page.viewport(320, 840);
  const { screen, tick, batches, poll } = await draw(2);
  await tick(0);
  await tick(1);
  const row = screen.getByRole('group', { name: /Rule 1/ });
  await row.getByRole('button', { name: /No matches seen/ }).click();
  const check = row.getByRole('button', { name: 'Check rule' });
  await check.click();
  const sheet = page.getByRole('dialog', { name: /Check rule #1/ });
  await expect.element(sheet.getByText(/0 outgoing matches/).first()).toBeVisible();
  await expect.element(sheet.getByText(/39.4 Mbit\/s arriving/).first()).toBeVisible();
  expect(sheet.element().scrollWidth).toBeLessThanOrEqual(sheet.element().clientWidth);
  await sheet.getByText('Preview summary').click();
  const preview = sheet.getByRole('textbox', { name: 'Summary preview' });
  const text = (preview.element() as HTMLTextAreaElement).value;
  expect(text).toContain('Rule #1');
  expect(text).not.toMatch(/192\.168|TV 0|443/);
  await tick(2);
  expect((preview.element() as HTMLTextAreaElement).value).toBe(text);
  const copy = vi.spyOn(navigator.clipboard, 'writeText').mockRejectedValue(new Error('denied'));
  await sheet.getByRole('button', { name: 'Copy summary' }).click();
  expect(copy).toHaveBeenCalledWith(text);
  await expect.element(preview).toHaveFocus();
  const requests = batches.length;
  await sheet.getByRole('button', { name: 'Watch for 30 seconds' }).click();
  await tick(3);
  await tick(4);
  await sheet.getByRole('button', { name: 'Cancel watch' }).click();
  await expect.element(sheet.getByText(/Cancelled.*Partial result/)).toBeVisible();
  await sheet.getByRole('button', { name: 'Start again' }).click();
  await tick(5);
  await tick(6);
  focusManager.setFocused(false);
  await expect.element(sheet.getByText(/Interrupted.*Partial result/)).toBeVisible();
  expect(batches).toHaveLength(requests);
  await userEvent.keyboard('{Escape}');
  await expect.element(check).toHaveFocus();
  poll();
  focusManager.setFocused(true);
  // Returning to the tab triggers an ordinary refresh. Let that response
  // land before supplying the two controlled samples.
  await vi.waitFor(() => {
    expect(batches.length).toBeGreaterThan(requests);
    expect(screen.client.isFetching()).toBe(0);
  });
  await tick(7);
  await tick(8);
  await expect.element(row.getByText('No matches seen')).toBeVisible();
});

test('reordering and unexpected generations pause associations without losing draft edits', async () => {
  const { screen, tick } = await draw(2);
  await tick(0);
  await tick(1);
  const row = screen.getByRole('group', { name: /Rule 2/ });
  await row.getByRole('button', { name: /64 packets\/s/ }).click();
  await row.getByRole('button', { name: 'View matches' }).click();
  await vi.waitFor(() => {
    expect(screen.getByRole('combobox', { name: 'Filter matches' }).element().textContent).toContain('Rule 2');
  });
  await row.getByRole('button', { name: 'Move up' }).click();
  await tick(2);
  await expect.element(screen.getByText('Unsaved changes').first()).toBeVisible();
  expect(screen.getByText(/Active · 64 packets/).query()).toBeNull();
  await tick(3, 'two');
  await screen.getByRole('button', { name: 'Refresh saved settings' }).click();
  await expect.element(screen.getByLabelText('Rule name')).toHaveValue('TV 1');
  await tick(4, 'two');
  await expect.element(screen.getByText('Unsaved changes').first()).toBeVisible();
});

test('automatic priorities alone show class traffic and a failed queue read cannot imply an outage', async () => {
  const { screen, tick } = await draw(0);
  await tick(0);
  await tick(1);
  await screen.getByRole('tab', { name: 'Priority activity' }).click();
  await expect.element(screen.getByRole('table', { name: /Class arrivals/ })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Check rule' }).query()).toBeNull();
  await tick(2, 'one', false);
  await expect.element(screen.getByText(/Unable to confirm queue state/).first()).toBeVisible();
  expect(screen.getByText(/aren’t shaped/).query()).toBeNull();
});

test('a filtered covered rule links back to the original blocking position', async () => {
  const { screen } = await draw(2, true);
  const search = screen.getByRole('searchbox', { name: 'Search rules' });
  await search.fill('#2');
  await screen.getByRole('button', { name: '#1', exact: true }).click();
  await expect.element(search).toHaveValue('');
  const first = screen.getByRole('group', { name: /Rule 1/ });
  await expect.element(first.getByRole('button', { name: /Rule 1.*TV 0/ })).toHaveFocus();
  await expect.element(first.getByLabelText('Rule name')).toHaveValue('TV 0');
});

test('a completed watch reports real coverage, supports a local comparison and sends no requests', async () => {
  const { screen, tick, batches } = await draw(2);
  await tick(0);
  const row = screen.getByRole('group', { name: /Rule 2/ });
  await row.getByRole('button', { name: /Rule 2.*TV 1/ }).click();
  await row.getByRole('button', { name: 'Check rule' }).click();
  const sheet = page.getByRole('dialog', { name: /Check rule #2/ });
  const requests = batches.length;
  await sheet.getByRole('button', { name: 'Watch for 30 seconds' }).click();
  for (let i = 1; i <= 13; i++) await tick(i);
  await expect.element(sheet.getByText('Complete', { exact: true })).toBeVisible();
  await expect.element(sheet.getByText(/1,920 outgoing matches.*30 s.*12 intervals/).first()).toBeVisible();
  await sheet.getByText('Compare two runs').click();
  await sheet.getByLabelText('Workload notes for this tab').fill('Private note');
  await sheet.getByRole('button', { name: 'Retain in this tab' }).click();
  await expect.element(sheet.getByText(/Start another watch/)).toBeVisible();
  expect(sheet.getByText(/Highest busy average/).query()).toBeNull();
  await sheet.getByText('Preview summary').click();
  const preview = sheet.getByRole('textbox', { name: 'Summary preview' }).element() as HTMLTextAreaElement;
  expect(preview.value).toContain('highest 0.8 ms');
  expect(preview.value).not.toContain('Private note');
  expect(batches).toHaveLength(requests);
});

test('a hung WAN sample expires on its own deadline while LAN rates stay fresh', async () => {
  const { screen, tick, batches } = await draw(2);
  await tick(0);
  await tick(1);
  const key = hookQueries.queueSample(2000).queryKey;
  const network = screen.client.getQueryData(key);
  if (!network) throw new Error('Missing network fixture');
  // Leave a short part of the existing five-second deadline on this
  // sample. No further query update should be necessary for expiry.
  const requests = batches.length;
  screen.client.setQueryData(key, { ...network, at: performance.now() - 4400 });
  await vi.waitFor(
    () => {
      const queues = screen.getByRole('region', { name: 'Internet queues' });
      expect(queues.getByText('Download', { exact: true }).element().parentElement?.textContent).toContain('Updates paused');
    },
    { timeout: 1600 },
  );
  await expect.element(screen.getByText('Active · 64 packets/s')).toBeVisible();
  expect(batches).toHaveLength(requests);
});

test('a class that runs above its share of the line is flagged after ten seconds, and leads to its activity', async () => {
  const { screen, tick } = await draw(2);
  await tick(0);
  await tick(1);
  const key = hookQueries.queueSample(2000).queryKey;
  const start = screen.client.getQueryData(key)?.at;
  if (start === undefined) throw new Error('Missing queue fixture');
  // Voice & games arrives at 256 Mbit/s on the fixture's 800 Mbit/s download: over its quarter
  const heavy = (i: number): CakeQdisc => {
    const q = cake(i, true);
    return { ...q, tins: (q.tins ?? []).map((t, n) => (n === 3 ? { ...t, sent_bytes: i * 80000000 } : t)) };
  };
  const feed = async (i: number) => {
    // the upload in priority mode too: a queue in another mode is the more serious note, and is shown first
    const up = cake(i, false);
    const upload: CakeQdisc = {
      ...up,
      options: { ...up.options, diffserv: 'diffserv4' },
      tins: Array.from({ length: 4 }, () => ({ ...(up.tins ?? [])[0] })),
    };
    screen.client.setQueryData(key, { at: start + (i - 1) * 2500, queuesOk: true, qdiscs: [heavy(i), upload] });
    await new Promise<void>((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          resolve();
        });
      });
    });
  };
  const warning = 'Download · Voice & games is above a quarter of the line. The extra loses its priority.';
  await feed(2);
  await feed(3);
  // one busy reading is not a pattern
  expect(screen.getByText(warning).elements()).toHaveLength(0);
  for (let i = 4; i <= 8; i++) await feed(i);
  await expect.element(screen.getByText(warning)).toBeVisible();
  // the warning's own link (the map has one too, for the selected priority)
  await screen.getByRole('button', { name: 'View Voice & games activity' }).first().click();
  const classes = screen.getByRole('table', { name: /Class arrivals/ });
  await expect.element(classes).toBeVisible();
  await expect.element(classes.getByRole('button', { name: 'Voice & games', exact: true })).toHaveFocus();
});
