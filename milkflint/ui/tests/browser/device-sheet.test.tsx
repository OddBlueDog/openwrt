// A device's side sheet against the pretend router: the live speed only where it means something (not for a
// wired device in access point mode, not for an offline one), the same first-seen line as Data usage, and its
// speed limit: what a save changes (the limit's section, WED and hardware offloading turned off), the
// subnet's own limit beside it, and a box that isn't a speed.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DeviceSheet } from '@/features/clients/device-sheet';
import { clientsQueries } from '@/features/clients/queries';
import type { ClientsData, Device, LimitsData } from '@/features/clients/api';
import type { Change, Section } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { NOW } from './fixtures';
import { growth, seenRecord } from './router';
import { renderWithProviders } from './render';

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

const MAC = 'aa:00:00:00:01:20';
const data: ClientsData = { devices: [], networks: [{ name: 'lan', ip: '192.168.1.1', prefix: 24 }] };
const wired: Device = {
  mac: MAC,
  name: 'nas',
  ip: '192.168.1.50',
  ipv6: [],
  duids: [],
  wifi: undefined,
  online: true,
  leaseExpires: undefined,
  reservation: undefined,
};
const phone: Device = {
  ...wired,
  mac: 'aa:bb:cc:00:01:02',
  name: 'phone',
  wifi: { band: '5 GHz', ssid: 'Home', signal: -50, snr: 40, rate: 500_000_000, connected: 100 },
};

beforeEach(() => {
  growth.on = true;
  growth.n = 0;
});

afterEach(async () => {
  growth.on = false;
  seenRecord.devices = {};
  await cleanup();
});

const sec = (type: string, name: string, values: Record<string, string> = {}): Section => ({
  '.type': type,
  '.name': name,
  ...values,
});

function limitsOf(over: Partial<LimitsData> = {}): LimitsData {
  return {
    limits: new Map(),
    network: [sec('interface', 'guest', { ipaddr: '192.168.2.1', netmask: '255.255.255.0' })],
    sqm: [sec('queue', 'guest', { interface: 'br-guest', enabled: '1', upload: '50000', download: '10000' })],
    milkflint: [],
    firewall: [sec('defaults', 'cfg01', { flow_offloading: '1' })],
    hwOffload: false,
    ...over,
  };
}

const WED_OFF: Change[] = [{ op: 'unset', config: 'milkflint', section: 'wifi', options: ['wed'] }];

async function open(
  device: Device,
  links: boolean,
  opts: { limits?: LimitsData | null; wed?: boolean; wedKnown?: boolean; onSave?: (c: Change[]) => void } = {},
): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <DeviceSheet
        device={device}
        data={data}
        links={links}
        limits={'limits' in opts ? opts.limits : limitsOf()}
        wed={{ on: opts.wed === true, known: opts.wedKnown !== false, offChanges: () => WED_OFF }}
        onClose={() => undefined}
        onSave={opts.onSave ?? (() => undefined)}
        onRemove={() => undefined}
      />
    </TooltipProvider>,
  );
}

test('a wired device on a router draws its live speed', async () => {
  await open(wired, true);
  await vi.waitFor(() => {
    expect(document.querySelector('[data-device-live]')).not.toBeNull();
  });
});

test('access point mode: a wired device has no live speed (bridged traffic is not counted)', async () => {
  const screen = await open(wired, false);
  await expect.element(screen.getByText('Wired')).toBeVisible();
  expect(document.querySelector('[data-device-live]')).toBeNull();
});

test('access point mode: a Wi-Fi device still has its live speed', async () => {
  await open(phone, false);
  await vi.waitFor(() => {
    expect(document.querySelector('[data-device-live]')).not.toBeNull();
  });
});

test('an offline device has no live speed', async () => {
  const screen = await open({ ...wired, online: false }, true);
  await expect.element(screen.getByText('Offline')).toBeVisible();
  expect(document.querySelector('[data-device-live]')).toBeNull();
});

test('the sheet shows the first-seen line, with the record start while the record is young', async () => {
  seenRecord.since = NOW - 3 * 86400;
  seenRecord.devices = { [MAC]: [NOW - 86400, NOW] };
  const screen = await open(wired, true);
  await expect.element(screen.getByText(/^First seen .*\(records began .*\)$/)).toBeVisible();
  seenRecord.since = NOW - 40 * 86400;
});

test('a device no Device control rule names: its read holds null, not an error, and the sheet says what it may do', async () => {
  const screen = await open(wired, true);
  await expect.element(screen.getByText('When it may use the internet')).toBeVisible();
  await vi.waitFor(() => {
    expect(screen.client.getQueryState(clientsQueries.control(MAC).queryKey)?.status).toBe('success');
  });
  expect(screen.client.getQueryData(clientsQueries.control(MAC).queryKey)).toBeNull();
});

test('a speed limit typed and saved: its section added, nothing else', async () => {
  const saved: Change[][] = [];
  const screen = await open(wired, true, { onSave: (c) => saved.push(c) });
  await screen.getByLabelText('Download').fill('25');
  await screen.getByLabelText('Upload').fill('5.5');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved).toEqual([
    [
      { op: 'add', config: 'dhcp', type: 'host', values: { mac: MAC, dns: '1', name: 'nas' } },
      {
        op: 'add',
        config: 'milkflint',
        type: 'speed_limit',
        name: 'sl_aa0000000120',
        values: { mac: MAC, download: '25000', upload: '5500' },
      },
    ],
  ]);
});

test('a limit the router has fills the boxes; emptied, its section goes', async () => {
  const saved: Change[][] = [];
  const limits = limitsOf({ limits: new Map([[MAC, { section: 'sl_aa0000000120', down: 20000, up: 0 }]]) });
  const screen = await open({ ...wired, reservation: sec('host', 'h1', { mac: MAC, name: 'nas' }) }, true, {
    limits,
    onSave: (c) => saved.push(c),
  });
  await expect.element(screen.getByLabelText('Download')).toHaveValue('20');
  await expect.element(screen.getByLabelText('Upload')).toHaveValue('');
  await screen.getByLabelText('Download').fill('');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved.at(-1)).toContainEqual({ op: 'delete', config: 'milkflint', section: 'sl_aa0000000120' });
});

test('with WED on, a limit saved turns WED and hardware flow offloading off', async () => {
  const saved: Change[][] = [];
  const screen = await open(wired, true, { wed: true, onSave: (c) => saved.push(c) });
  await screen.getByLabelText('Download').fill('10');
  await expect.element(screen.getByText('Saving turns hardware offloading (WED) off')).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  const changes = saved[0] ?? [];
  expect(changes[0]).toEqual(WED_OFF[0]);
  expect(changes.at(-1)).toEqual({ op: 'set', config: 'firewall', section: 'cfg01', values: { flow_offloading_hw: '0' } });
});

test('hardware flow offloading on: the sheet says a save turns it off', async () => {
  const saved: Change[][] = [];
  const screen = await open(wired, true, { limits: limitsOf({ hwOffload: true }), onSave: (c) => saved.push(c) });
  await screen.getByLabelText('Upload').fill('2');
  await expect.element(screen.getByText('Saving turns hardware flow offloading off')).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]?.at(-1)).toEqual({ op: 'set', config: 'firewall', section: 'cfg01', values: { flow_offloading_hw: '0' } });
});

test('a device on a limited subnet: the subnet’s limit shows beside its own', async () => {
  const screen = await open({ ...wired, ip: '192.168.2.40' }, true);
  await expect
    .element(
      screen.getByText(
        'Guests has a limit of its own, ↓ 50 · ↑ 10 Mbit/s for all its devices together: this device’s sits inside it.',
      ),
    )
    .toBeVisible();
});

test('a box that isn’t a speed: the sheet says so and won’t save', async () => {
  const screen = await open(wired, true);
  await screen.getByLabelText('Download').fill('0.2');
  await expect.element(screen.getByText('Use 0.5 to 10,000 Mbit/s, or leave it empty for no limit.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
});

test('access point mode: no boxes, the sheet says limits work in router mode', async () => {
  const screen = await open(wired, false);
  await expect.element(screen.getByText(/Speed limits work in router mode/)).toBeVisible();
  expect(document.querySelector('#dev-limit-down')).toBeNull();
});

test('until WED’s setting is read, no boxes: a limit saved then couldn’t turn WED off', async () => {
  const screen = await open(wired, true, { wedKnown: false });
  await expect.element(screen.getByText('Reading its speed limit…')).toBeVisible();
  expect(document.querySelector('#dev-limit-down')).toBeNull();
});
