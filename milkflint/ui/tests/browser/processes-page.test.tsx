// System -> Processes in a real browser against a pretend router: live CPU
// diffing, answer strip summary, sorting, kind/search filtering, inline row
// details, Pause/Resume, immediate signal for non-critical processes, and
// confirmation dialogs for SIGKILL and core router daemons.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ProcessesPage } from '@/features/processes/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const state = vi.hoisted(() => ({
  reads: 0,
  unsupported: false,
  signals: [] as { pid: number; signal: string; start: string }[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (`${object} ${method}` === 'milkflint processes') {
        if (state.unsupported) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
        const n = state.reads++;
        const proc = (
          pid: number,
          name: string,
          rss: number,
          ticks: number,
          over: Partial<{ kernel: boolean; state: string; threads: number; start: number; user: string }> = {},
        ): unknown => ({
          pid,
          ppid: over.kernel === true ? 2 : pid === 1 ? 0 : 1,
          name,
          state: over.state ?? 'S',
          ticks,
          threads: over.threads ?? 1,
          start: over.start ?? 100,
          kernel: over.kernel ?? false,
          user: over.user ?? (over.kernel === true ? 'root' : name === 'hostapd' ? 'network' : 'root'),
          rss,
          cmd: over.kernel === true ? '' : `/usr/sbin/${name} --run`,
        });
        return Promise.resolve(
          schema.parse({
            uptime: 3600 + n,
            cpu: { total: 40_000 + 400 * n, idle: 36_000 + 300 * n },
            cores: 4,
            memory: { total: 512_000_000, available: 312_000_000 },
            processes: [
              proc(1, 'procd', 1_000_000, 10, { start: 1 }),
              proc(100, 'hostapd', 4_000_000, 500 + 60 * n, { state: 'R', threads: 2, start: 200 }),
              proc(101, 'dnsmasq', 9_000_000, 50, { user: 'dnsmasq', start: 250 }),
              proc(500, 'iperf3', 6_000_000, 200 + 40 * n, { state: 'R', start: 900 }),
              proc(2, 'kthreadd', 0, 0, { kernel: true, state: 'I', start: 1 }),
            ],
          }),
        );
      }
      if (`${object} ${method}` === 'milkflint.processes signal') {
        state.signals.push({
          pid: Number(params['pid']),
          signal: String(params['signal']),
          start: String(params['start']),
        });
        return Promise.resolve(schema.parse({ ok: true }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
    },
  };
});

beforeEach(() => {
  state.reads = 0;
  state.unsupported = false;
  state.signals = [];
});

afterEach(async () => {
  await cleanup();
});

async function openPage(): Promise<void> {
  await renderWithProviders(
    <TooltipProvider>
      <ProcessesPage />
    </TooltipProvider>,
    { path: '/processes' },
  );
  // Second reading arrives after 1 s and fills in live CPU % (hostapd: 60 / 400 = 15%)
  await vi.waitFor(
    () => {
      expect(page.getByRole('cell', { name: '15%' }).elements()).toHaveLength(1);
    },
    { timeout: 3000 },
  );
}

test('shows summary answer strip, live CPU shares, expandable details and filters', async () => {
  await openPage();
  const summary = page.getByRole('region', { name: 'Process summary' });
  await expect.element(summary).toBeVisible();
  await expect.element(summary.getByText('4 cores · 2 running')).toBeVisible();
  await expect.element(summary.getByText(/4 programs · 1 kernel · 6 threads/)).toBeVisible();

  // Kernel threads and PID 1 have no signal buttons
  expect(page.getByRole('button', { name: /Terminate procd/ }).elements()).toHaveLength(0);
  expect(page.getByRole('button', { name: /Terminate kthreadd/ }).elements()).toHaveLength(0);

  // Expanding dnsmasq reveals full command, parent and memory share
  const toggle = page.getByRole('button', { name: /^dnsmasq/ });
  await toggle.click();
  await expect.element(toggle).toHaveAttribute('aria-expanded', 'true');
  const details = document.getElementById(toggle.element().getAttribute('aria-controls') ?? '');
  expect(details?.textContent).toContain('/usr/sbin/dnsmasq --run');
  expect(details?.textContent).toContain('Started byprocd (1)');

  // Filtering by search finds a single process by user
  await page.getByRole('searchbox', { name: /Find a process/ }).fill('network');
  await expect.element(page.getByText('Showing 1 of 5 processes')).toBeVisible();
});

test('signals run immediately for non-critical TERM and confirm for KILL and core daemons', async () => {
  await openPage();

  // Ordinary program + TERM sends straight away with pid + start timestamp
  await page.getByRole('button', { name: 'Terminate iperf3 (PID 500)' }).click();
  await expect.poll(() => state.signals).toEqual([{ pid: 500, signal: 'TERM', start: '900' }]);

  // Ordinary program + KILL asks first
  await page.getByRole('button', { name: 'Kill iperf3 (PID 500)' }).click();
  const killDialog = page.getByRole('dialog');
  await expect.element(killDialog.getByText(/Forces the kernel to stop the process at once/)).toBeVisible();
  expect(state.signals).toHaveLength(1);
  await killDialog.getByRole('button', { name: 'Send SIGKILL' }).click();
  await expect
    .poll(() => state.signals)
    .toEqual([
      { pid: 500, signal: 'TERM', start: '900' },
      { pid: 500, signal: 'KILL', start: '900' },
    ]);

  // Core daemon (dnsmasq) + TERM asks first with plain-English consequence
  await page.getByRole('button', { name: 'Terminate dnsmasq (PID 101)' }).click();
  const daemonDialog = page.getByRole('dialog');
  await expect.element(daemonDialog.getByText(/Devices stop getting DHCP leases and DNS answers/)).toBeVisible();
  await daemonDialog.getByRole('button', { name: 'Send SIGTERM' }).click();
  await expect.poll(() => state.signals).toHaveLength(3);
  expect(state.signals[2]).toEqual({ pid: 101, signal: 'TERM', start: '250' });
});

test('pause switches live status to Paused; older firmware shows upgrade note', async () => {
  await openPage();
  await page.getByRole('button', { name: 'Pause' }).click();
  await expect.element(page.getByText('Not polling')).toBeVisible();
  await expect.element(page.getByRole('button', { name: 'Resume' })).toBeVisible();

  await cleanup();
  state.unsupported = true;
  await renderWithProviders(
    <TooltipProvider>
      <ProcessesPage />
    </TooltipProvider>,
    { path: '/processes' },
  );
  await expect.element(page.getByText(/can’t list its processes yet/)).toBeVisible();
});
