// A device's side sheet against the pretend router: the live speed only where it means something (not for a
// wired device in access point mode, not for an offline one), the same first-seen line as Data usage, and its
// speed limit: what a save changes (the limit's section, WED and hardware offloading turned off), the
// subnet's own limit beside it, and a box that isn't a speed; and its last 24 hours of data usage.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { DeviceSheet } from '@/features/clients/device-sheet';
import { clientsQueries } from '@/features/clients/queries';
import type { ClientsData, Device, LimitsData } from '@/features/clients/api';
import type { Change, Section } from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { NOW } from './fixtures';
import { growth, seenRecord, usageHistory } from './router';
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
const MAIN = { name: 'lan', ip: '192.168.1.1', prefix: 24, label: 'Main network' };
const data: ClientsData = { devices: [], networks: [MAIN], unserved: [], hosts: [] };
const wired: Device = {
  mac: MAC,
  name: 'nas',
  ip: '192.168.1.50',
  now: '192.168.1.50',
  leases: ['192.168.1.50'],
  ipv6: [],
  duids: [],
  wifi: undefined,
  wired: undefined,
  online: true,
  leaseExpires: undefined,
  hosts: [],
  fixed: [],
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
  usageHistory.on = false;
  usageHistory.shape = 'busy';
  await cleanup();
});

const sec = (type: string, name: string, values: Record<string, string | string[]> = {}): Section => ({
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
  opts: {
    limits?: LimitsData | null;
    wed?: boolean;
    wedKnown?: boolean;
    onSave?: (c: Change[]) => void;
    data?: ClientsData;
  } = {},
): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <DeviceSheet
        device={device}
        data={opts.data ?? data}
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

test('a wired device’s port and its speed, and a word about a port others share', async () => {
  const on = (shared: boolean): Device => ({ ...wired, wired: { port: 'lan2', speed: 1000, shared } });
  const screen = await open(on(false), false);
  await expect.element(screen.getByText('Wired · LAN 2')).toBeVisible();
  await expect.element(screen.getByText('1 Gbit/s')).toBeVisible();
  expect(screen.getByText(/own cable may be slower/).query()).toBeNull();
  await cleanup();
  const shared = await open(on(true), false);
  await expect.element(shared.getByText(/own cable may be slower/)).toBeVisible();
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

test('an offline device shows the recorded day it was last seen and has no live speed', async () => {
  seenRecord.devices = { [MAC]: [NOW - 86400, NOW] };
  const screen = await open({ ...wired, online: false }, true);
  await expect.element(screen.getByText('Offline')).toBeVisible();
  await expect.element(screen.getByText('Last seen', { exact: true })).toBeVisible();
  await expect.element(screen.getByText(/^\d{1,2} Nov 2026$/)).toBeVisible();
  expect(document.querySelector('[data-device-live]')).toBeNull();
});

test('the sheet shows the first-seen line, with the record start while the record is young', async () => {
  seenRecord.since = NOW - 3 * 86400;
  seenRecord.devices = { [MAC]: [NOW - 86400, NOW] };
  const screen = await open(wired, true);
  await expect.element(screen.getByText(/^First seen .*\(records began .*\)$/)).toBeVisible();
  await expect.element(screen.getByText('Last seen', { exact: true })).not.toBeInTheDocument();
  seenRecord.since = NOW - 40 * 86400;
});

test('its last 24 hours: how much and when, and the way to its data usage', async () => {
  usageHistory.on = true;
  const screen = await open({ ...wired, mac: '5c:e9:1e:00:03:a3' }, true);
  await expect.element(screen.getByRole('heading', { name: 'Last 24 hours' })).toBeVisible();
  // 4 * 40 MB in 24 h; 4 * 40 MB / 10 uploaded
  await vi.waitFor(() => {
    expect(document.body.textContent).toContain('download 152.6 MB · upload 15.3 MB');
    const chart = document.querySelector('svg[aria-label^="Download and upload"]');
    expect(chart?.querySelectorAll('path').length).toBe(2);
  });
  expect(document.body.textContent).toMatch(/History since \d\d:\d\d/);
  await expect
    .element(screen.getByRole('link', { name: 'Its data usage' }))
    .toHaveAttribute('href', expect.stringContaining('#/data-statistics/5c'));
});

test('its last 24 hours while none are kept, just turned on, and with nothing moved', async () => {
  const off = await open(wired, true);
  await expect
    .element(off.getByText(/isn’t keeping a 24-hour history.*turn on “Keep a 24-hour history per device”/))
    .toBeVisible();
  await cleanup();
  usageHistory.on = true;
  usageHistory.shape = 'fresh';
  const fresh = await open(wired, true);
  await expect.element(fresh.getByText(/The first figures come about 5 minutes after/)).toBeVisible();
  await cleanup();
  usageHistory.shape = 'idle';
  const idle = await open(wired, true);
  await expect.element(idle.getByText('Nothing has moved yet')).toBeVisible();
  expect(document.body.textContent).toContain('download 0 B · upload 0 B');
});

test('access point mode, or a list of reservations: no data usage, which only a router counts', async () => {
  usageHistory.on = true;
  const screen = await open(phone, false);
  await expect.element(screen.getByRole('heading', { name: 'phone' })).toBeVisible();
  expect(screen.getByText('Last 24 hours').query()).toBeNull();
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
  const screen = await open({ ...wired, hosts: [sec('host', 'h1', { mac: MAC, name: 'nas' })] }, true, {
    limits,
    onSave: (c) => saved.push(c),
  });
  await expect.element(screen.getByLabelText('Download')).toHaveValue('20');
  await expect.element(screen.getByLabelText('Upload')).toHaveValue('');
  await screen.getByLabelText('Download').fill('');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved.at(-1)).toContainEqual({ op: 'delete', config: 'milkflint', section: 'sl_aa0000000120' });
});

test('behind a repeater: the sheet says a limit and Device control don’t reach it, and what is saved is its own', async () => {
  const saved: Change[][] = [];
  const repeater = '02:aa:00:00:00:01';
  const server: Device = { ...wired, behind: { mac: repeater, name: 'hall-repeater', band: '5 GHz' } };
  const said = [
    /^A limit set here has no effect while the device is behind hall-repeater/,
    /^Device control goes by MAC address/,
  ];
  const screen = await open(server, true, { onSave: (c) => saved.push(c) });
  for (const text of said) await expect.element(screen.getByText(text)).toBeVisible();
  await screen.getByLabelText('Download').fill('25');
  await screen.getByRole('switch', { name: 'Always give it the same address' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]?.map((c) => (c.op === 'add' ? [c.type, c.values['mac'], c.values['ip']] : c))).toEqual([
    ['host', MAC, '192.168.1.50'],
    ['speed_limit', MAC, undefined],
  ]);
  await cleanup();

  // with a limit from before it moved there; a repeater that gave no name is called by its MAC
  const limits = limitsOf({ limits: new Map([[MAC, { section: 'sl_aa0000000120', down: 20000, up: 0 }]]) });
  const limited = await open({ ...server, behind: { mac: repeater, name: undefined, band: undefined } }, true, { limits });
  await expect.element(limited.getByText(/has no effect while the device is behind 02:aa:00:00:00:01/)).toBeVisible();
  await cleanup();

  const direct = await open(wired, true, { limits });
  await expect.element(direct.getByLabelText('Download')).toHaveValue('20');
  for (const text of said) expect(direct.getByText(text).elements()).toHaveLength(0);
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

// ---- its fixed addresses: one on each network ----

const GUEST = { name: 'guest', ip: '192.168.9.1', prefix: 24, label: 'Visitors' };
const CAMS = { name: 'net1', ip: '10.20.0.1', prefix: 16, label: 'Cameras' };
const ONE_ADDRESS = sec('host', 'h1', { mac: MAC, name: 'nas', dns: '1', ip: '192.168.1.20' });
const ON_GUEST = sec('host', 'h2', { mac: MAC, name: 'nas', dns: '1', ip: '192.168.9.48' });
const LAPTOP = '02:00:00:00:00:31';

/** The router with the main network, a guest network and a subnet; the device's sections among `hosts`. */
function networksData(hosts: Section[], devices: ClientsData['devices'] = []): ClientsData {
  return { devices, networks: [MAIN, GUEST, CAMS], unserved: [], hosts };
}

const withHosts = (hosts: Section[]): Device => ({
  ...wired,
  hosts: hosts.filter((h) => h['mac'] === MAC),
  fixed: hosts.flatMap((h) => (h['mac'] === MAC && typeof h['ip'] === 'string' ? [h['ip']] : [])),
});

test('with only the main network, one box as the sheet always had: no network names, nothing to add', async () => {
  const saved: Change[][] = [];
  const screen = await open(wired, true, { onSave: (c) => saved.push(c) });
  await screen.getByRole('switch', { name: 'Always give it the same address' }).click();
  // it starts at the address it has now
  await expect.element(screen.getByRole('textbox', { name: 'IP address' })).toHaveValue('192.168.1.50');
  await expect.element(screen.getByText(/^Handy for port forwards and printers\./)).toBeVisible();
  expect(screen.getByText(/One address on each network/).elements()).toHaveLength(0);
  expect(screen.getByText('Main network').elements()).toHaveLength(0);
  expect(screen.getByText(/Add an address/).elements()).toHaveLength(0);
  await screen.getByRole('textbox', { name: 'IP address' }).fill('10.0.0.5');
  await expect.element(screen.getByText('Use an address in your network (192.168.1.0/24).')).toBeVisible();
  await screen.getByRole('textbox', { name: 'IP address' }).fill('192.168.1.60');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([
    { op: 'add', config: 'dhcp', type: 'host', values: { mac: MAC, name: 'nas', dns: '1', ip: '192.168.1.60' } },
  ]);
});

test('an address on another network: lines named with their ranges; the one added starts at the same host number and takes the focus', async () => {
  const saved: Change[][] = [];
  const screen = await open(withHosts([ONE_ADDRESS]), true, {
    data: networksData([ONE_ADDRESS]),
    onSave: (c) => saved.push(c),
  });
  await expect.element(screen.getByRole('textbox', { name: 'Main network' })).toHaveValue('192.168.1.20');
  await expect.element(screen.getByText('192.168.1.0/24')).toBeVisible();
  // A single saved address can be removed directly too.
  await expect.element(screen.getByRole('button', { name: 'Remove the address on Main network' })).toBeVisible();
  await screen.getByRole('combobox', { name: 'Add an address on another network' }).click();
  // the networks it has none on, with their ranges
  await expect.element(screen.getByRole('option', { name: 'Cameras 10.20.0.0/16' })).toBeVisible();
  expect(screen.getByRole('option', { name: /Main network/ }).elements()).toHaveLength(0);
  await screen.getByRole('option', { name: /Visitors/ }).click();
  const visitors = screen.getByRole('textbox', { name: 'Visitors' });
  await expect.element(visitors).toHaveValue('192.168.9.20');
  await expect.element(visitors).toHaveFocus();
  await expect.element(screen.getByText('192.168.9.0/24')).toBeVisible();
  // one network left: a button for it
  await expect.element(screen.getByRole('button', { name: 'Add an address on Cameras' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Remove the address on Visitors' })).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([
    {
      op: 'add',
      config: 'dhcp',
      type: 'host',
      values: { mac: MAC, name: 'nas', dns: '1', ip: '192.168.9.20', hostid: '20' },
    },
    { op: 'set', config: 'dhcp', section: 'h1', values: { hostid: '20' } },
  ]);
});

test('adding one by keyboard: the list opens, a network is picked, and typing goes over its address', async () => {
  const screen = await open(withHosts([ONE_ADDRESS]), true, { data: networksData([ONE_ADDRESS]) });
  screen.getByRole('combobox', { name: 'Add an address on another network' }).element().focus();
  await userEvent.keyboard('{Enter}');
  await expect.element(screen.getByRole('option', { name: /Visitors/ })).toBeVisible();
  await userEvent.keyboard('{Enter}');
  const visitors = screen.getByRole('textbox', { name: 'Visitors' });
  await expect.element(visitors).toHaveFocus();
  // the address it starts with is selected: what's typed replaces it
  await userEvent.keyboard('192.168.9.7');
  await expect.element(visitors).toHaveValue('192.168.9.7');
});

test('removing a line: only its section goes, the focus moves to the next line, the name stays on the other', async () => {
  const saved: Change[][] = [];
  const hosts = [ONE_ADDRESS, ON_GUEST];
  const screen = await open(withHosts(hosts), true, { data: networksData(hosts), onSave: (c) => saved.push(c) });
  await screen.getByRole('button', { name: 'Remove the address on Main network' }).click();
  await expect.element(screen.getByRole('textbox', { name: 'Visitors' })).toHaveFocus();
  expect(screen.getByRole('textbox', { name: 'Main network' }).elements()).toHaveLength(0);
  // the network is free again
  await expect.element(screen.getByRole('combobox', { name: 'Add an address on another network' })).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([{ op: 'delete', config: 'dhcp', section: 'h1' }]);
});

test('renamed: every section; switched off: every address goes, the name stays', async () => {
  const saved: Change[][] = [];
  const hosts = [ONE_ADDRESS, ON_GUEST];
  const screen = await open(withHosts(hosts), true, { data: networksData(hosts), onSave: (c) => saved.push(c) });
  await screen.getByRole('textbox', { name: 'Name' }).fill('backup-nas');
  await screen.getByRole('switch', { name: 'Always give it the same address' }).click();
  expect(screen.getByRole('textbox', { name: 'Main network' }).elements()).toHaveLength(0);
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'backup-nas' } },
    { op: 'unset', config: 'dhcp', section: 'h1', options: ['ip'] },
    { op: 'delete', config: 'dhcp', section: 'h2' },
  ]);
});

test('each line says what’s wrong with it; another device using an address is a warning that doesn’t stop a save', async () => {
  const hosts = [ONE_ADDRESS, ON_GUEST, sec('host', 'h3', { mac: LAPTOP, name: 'laptop', ip: '10.20.0.30' })];
  const devices = [{ ...wired, mac: LAPTOP, name: 'laptop', now: '192.168.9.77', leases: ['192.168.9.77'], online: true }];
  const screen = await open(withHosts(hosts), true, { data: networksData(hosts, devices) });
  const visitors = screen.getByRole('textbox', { name: 'Visitors' });
  await visitors.fill('192.168.1.48');
  await expect
    .element(screen.getByText('That’s an address on Main network: this one is for Visitors (192.168.9.0/24).'))
    .toBeVisible();
  await expect.element(visitors).toHaveAttribute('aria-invalid', 'true');
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await visitors.fill('192.168.9.77');
  await expect
    .element(screen.getByText('laptop is using this address now: this device gets it once laptop lets it go.'))
    .toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeEnabled();
  // the range and the error describe the box, for a screen reader
  await screen.getByRole('button', { name: 'Add an address on Cameras' }).click();
  const cams = screen.getByRole('textbox', { name: 'Cameras' });
  await cams.fill('10.20.0.30');
  await expect.element(screen.getByText('Already reserved for laptop.')).toBeVisible();
  const described = cams.element().getAttribute('aria-describedby') ?? '';
  expect(described.split(' ').map((id) => document.getElementById(id)?.textContent)).toEqual([
    '10.20.0.0/16',
    'Already reserved for laptop.',
  ]);
});

test('an address on no network now is shown with what to do, and doesn’t stop a rename', async () => {
  const saved: Change[][] = [];
  const stale = sec('host', 'h2', { mac: MAC, name: 'nas', ip: '172.16.0.9' });
  const hosts = [ONE_ADDRESS, stale];
  const screen = await open(withHosts(hosts), true, { data: networksData(hosts), onSave: (c) => saved.push(c) });
  await expect.element(screen.getByText('Not on any network now')).toBeVisible();
  await expect
    .element(screen.getByText('None of your networks has this address any more, so this does nothing: change it, or remove it.'))
    .toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Remove 172.16.0.9' })).toBeVisible();
  await screen.getByRole('textbox', { name: 'Name' }).fill('nas2');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'nas2', hostid: '20' } },
    { op: 'set', config: 'dhcp', section: 'h2', values: { name: 'nas2', hostid: '20' } },
  ]);
});

test('its only address, on no network now, can be removed there: the switch goes off, the name stays', async () => {
  const saved: Change[][] = [];
  const stale = sec('host', 'h2', { mac: MAC, name: 'nas', ip: '172.16.0.9' });
  const screen = await open(withHosts([stale]), true, { data: networksData([stale]), onSave: (c) => saved.push(c) });
  await screen.getByRole('button', { name: 'Remove 172.16.0.9' }).click();
  const toggle = screen.getByRole('switch', { name: 'Always give it the same address' });
  await expect.element(toggle).not.toBeChecked();
  await expect.element(toggle).toHaveFocus();
  expect(screen.getByText('Not on any network now').elements()).toHaveLength(0);
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect(saved[0]).toEqual([{ op: 'unset', config: 'dhcp', section: 'h2', options: ['ip'] }]);
});

test('online on another network: its line says when the address applies', async () => {
  const hosts = [ONE_ADDRESS, ON_GUEST];
  const screen = await open({ ...withHosts(hosts), now: '192.168.9.130', ip: '192.168.9.130' }, true, {
    data: networksData(hosts),
  });
  await expect.element(screen.getByText('It’s on Visitors now: it gets this address once it joins Main network.')).toBeVisible();
});

test('a section shared with another MAC says so', async () => {
  const shared = sec('host', 'h1', { mac: [LAPTOP, MAC], name: 'nas', ip: '192.168.1.20' });
  const device: Device = { ...wired, hosts: [shared], fixed: ['192.168.1.20'] };
  const devices = [{ ...wired, mac: LAPTOP, name: 'dock', online: false }];
  const screen = await open(device, true, { data: networksData([shared], devices) });
  await expect.element(screen.getByText(/^Shared with dock, as LuCI set it up/)).toBeVisible();
});

test('a save without a rename leaves every section’s name: one LuCI shared keeps the other device’s', async () => {
  const saved: Change[][] = [];
  // its own on the main network, and one LuCI made for it and the dock on the guest network, named for the dock
  const own = sec('host', 'h1', { mac: MAC, name: 'laptop', ip: '192.168.1.20' });
  const shared = sec('host', 'h2', { mac: [MAC, LAPTOP], name: 'dock', ip: '192.168.9.50' });
  const device: Device = { ...wired, name: 'laptop', hosts: [own, shared], fixed: ['192.168.1.20', '192.168.9.50'] };
  const screen = await open(device, true, { data: networksData([own, shared]), onSave: (c) => saved.push(c) });
  await screen.getByLabelText('Download').fill('25');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  expect((saved[0] ?? []).filter((c) => c.config === 'dhcp')).toEqual([]);
  // a rename is written, the shared one too (the line says so)
  await cleanup();
  const again = await open(device, true, { data: networksData([own, shared]), onSave: (c) => saved.push(c) });
  await again.getByRole('textbox', { name: 'Name' }).fill('work-laptop');
  await again.getByRole('button', { name: 'Save & apply' }).click();
  expect((saved[1] ?? []).filter((c) => c.config === 'dhcp')).toEqual([
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'work-laptop' } },
    { op: 'set', config: 'dhcp', section: 'h2', values: { name: 'work-laptop' } },
  ]);
});

test('on a phone: the lines, their buttons and the add control fit the sheet, a long network name too', async () => {
  await page.viewport(360, 740);
  const hosts = [ONE_ADDRESS, ON_GUEST];
  const long = { ...networksData(hosts), networks: [MAIN, GUEST, { ...CAMS, label: 'Attic workshop and garden office' }] };
  const screen = await open(withHosts(hosts), true, { data: long });
  await expect.element(screen.getByRole('textbox', { name: 'Visitors' })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Add an address on Attic workshop and garden office' })).toBeVisible();
  const sheet = screen.getByRole('dialog').element().getBoundingClientRect();
  for (const el of screen.getByRole('dialog').element().querySelectorAll('input, button, [role="combobox"]')) {
    expect(el.getBoundingClientRect().right, el.getAttribute('aria-label') ?? el.id).toBeLessThanOrEqual(sheet.right);
  }
  await page.viewport(1280, 800);
});
