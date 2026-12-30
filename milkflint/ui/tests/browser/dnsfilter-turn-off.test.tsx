// Turning Filtered Milk off with apps blocked: it asks first, naming whose
// app blocks stop (saved ones, and those set for a while from a card), and
// only turns off when told to. With no app blocked it turns off at once.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as DeviceControl from '@/features/device-control/api';
import type * as Api from '@/features/dnsfilter/api';
import { StatusCard } from '@/features/dnsfilter/page';
import type { Section } from '@/lib/api/uci';
import { answer } from './router';
import { renderWithProviders } from './render';

const router = vi.hoisted((): { sections: Section[]; blockNow: object } => ({ sections: [], blockNow: {} }));
const turned = vi.fn<(on: boolean) => void>();

vi.mock('@/features/dnsfilter/api', async (importOriginal) => ({
  ...(await importOriginal<typeof Api>()),
  loadSettings: (): Promise<Api.DnsFilterData> => Promise.resolve({ sections: router.sections, catalog: { lists: [], own: [] } }),
  loadHousehold: () => Promise.resolve({ networks: ['lan'], devices: [] }),
  enableFilter: (on: boolean) => {
    turned(on);
    return Promise.resolve();
  },
}));
vi.mock('@/features/device-control/api', async (importOriginal) => {
  const real = await importOriginal<typeof DeviceControl>();
  return {
    ...real,
    getStatus: () =>
      Promise.resolve({
        ...(answer('busy', 'milkflint.devicecontrol', 'status', {}) as DeviceControl.DcStatus),
        blockNow: router.blockNow,
      }),
  };
});

const section = (type: string, name: string, values: Record<string, string | string[]>): Section => ({
  '.type': type,
  '.name': name,
  ...values,
});
const SAM = section('person', 'devctl_sam1', { name: 'Sam', device: ['02:00:00:00:00:01'] });
const ALEX = section('person', 'devctl_alex', { name: 'Alex', device: ['02:00:00:00:00:02'] });

const status: Api.DnsFilterStatus = {
  installed: true,
  enabled: true,
  mode: 'block',
  fallback: 'open',
  state: { state: 'filtering', redirect: true, index: null, ends: 0 },
  front: { uptime: 60, index: 'ab', entries: 10, lists: 0, asked: 0, blocked: 0, paused: 0, quarantined: null },
  update: null,
  adguardhome: false,
  access_point: false,
  memory: { lists: 0, unknown: 0, needed_kb: 4096, available_kb: 500_000, reserve_kb: 50_000, ok: true },
};

afterEach(async () => {
  await cleanup();
  turned.mockClear();
  router.sections = [];
  router.blockNow = {};
});

test('with app blocks it asks first: Cancel leaves it on, Turn off turns it off', async () => {
  router.sections = [
    SAM,
    ALEX,
    section('devctl_apps', 'devctl_sam1_a1', { target: 'devctl_sam1', app: ['tiktok'] }),
    section('devctl_apps', 'net_lan_a1', { target: 'net_lan', app: ['roblox'] }),
  ];
  const screen = await renderWithProviders(<StatusCard status={status} />);
  const power = screen.getByRole('switch', { name: 'Filtered Milk' });
  const dialog = screen.getByRole('dialog', { name: 'Turn off Filtered Milk?' });
  // the names come with the settings
  await expect
    .poll(async () => {
      if (dialog.query() === null) await power.click();
      return dialog.query()?.textContent ?? '';
    })
    .toMatch(/Apps will stop being blocked for: Sam and Everyone on Main network\./);
  await expect.element(dialog.getByText(/The app blocks are kept/)).toBeVisible();
  expect(dialog.element().textContent).not.toContain('Alex');
  expect(turned).not.toHaveBeenCalled();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  await expect.element(power).toBeChecked();
  expect(turned).not.toHaveBeenCalled();
  await power.click();
  await dialog.getByRole('button', { name: 'Turn off' }).click();
  await expect.poll(() => turned.mock.calls).toEqual([[false]]);
  await expect.element(dialog).not.toBeInTheDocument();
});

test('apps blocked for a while from a card count too', async () => {
  router.sections = [SAM, ALEX];
  router.blockNow = { devctl_alex: { apps: ['tiktok'], until: 0 } };
  const screen = await renderWithProviders(<StatusCard status={status} />);
  await vi.waitFor(() => {
    expect(screen.client.isFetching()).toBe(0);
  });
  await screen.getByRole('switch', { name: 'Filtered Milk' }).click();
  await expect.element(screen.getByText('Apps will stop being blocked for: Alex.')).toBeVisible();
  expect(turned).not.toHaveBeenCalled();
});

test('with no app blocked it turns off at once', async () => {
  router.sections = [SAM];
  const screen = await renderWithProviders(<StatusCard status={status} />);
  await vi.waitFor(() => {
    expect(screen.client.isFetching()).toBe(0);
  });
  await screen.getByRole('switch', { name: 'Filtered Milk' }).click();
  await expect.poll(() => turned.mock.calls).toEqual([[false]]);
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
});
