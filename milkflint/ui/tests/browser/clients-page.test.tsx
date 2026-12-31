// All devices in a real browser, against the pretend router's busy
// household: the All | Wi-Fi | Wired switch (Wired is empty: no device
// answers on a cable), the search by an IPv6 address or a DUID showing what
// it was found by, a device's sheet with its addresses and their copy
// buttons (the MAC among them, not under its name), a fixed address on a
// guest network, devices that have left removed, and an address that opens on
// one device (Home's traffic map leads there).
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ClientsPage } from '@/features/clients/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';
import { extraHosts, growth } from './router';
import { loadClients } from '@/features/clients/api';
import { refreshDevices } from '@/features/clients/queries';

/** The neighbour table (devices that left linger in it), and what forget was asked. */
const pretend = vi.hoisted(() => ({
  neighbors: [] as {
    ip: string;
    mac: string;
    dev: string;
    state: number;
    active?: boolean;
    answered?: number;
    via_wifi?: boolean;
  }[],
  forgot: [] as string[][],
  failNeighbors: false,
  roaming: false,
  checks: [] as Record<string, unknown>[],
  responds: '',
  /** the ports wired devices are on, by MAC */
  links: {},
  /** told of each uci write call (set, add, delete, apply…) */
  onUci: undefined as ((method: string) => void) | undefined,
  /** the uci writes a save made, each its method and arguments */
  writes: [] as { method: string; params: Record<string, unknown> }[],
  /** the Apple TV answers again by the time it's forgotten */
  tvBack: true,
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      if (object === 'uci' && method !== 'revert') pretend.writes.push({ method, params });
      return Promise.resolve();
    },
    call: async (
      object: string,
      method: string,
      params: Record<string, unknown>,
      schema?: { parse: (v: unknown) => unknown },
    ) => {
      const { answer } = await import('./router');
      let raw: unknown;
      if (`${object} ${method}` === 'milkflint neighbors') {
        if (pretend.failNeighbors) throw new Error('Neighbour table unavailable');
        raw = { neighbors: pretend.neighbors };
      } else if (pretend.roaming && object === 'iwinfo' && method === 'assoclist') {
        const joined = params['device'] === 'phy0-ap0';
        raw = {
          results:
            joined || params['device'] === 'phy1-ap1'
              ? [{ mac: joined ? 'AA:00:00:00:01:20' : 'aa:00:00:00:01:20', connected_time: joined ? 2 : 500 }]
              : [],
        };
      } else if (object === 'milkflint.diagnostics' && method === 'ping') {
        pretend.checks.push(params);
        if (pretend.responds !== '')
          pretend.neighbors = [{ ip: String(params['host']), mac: pretend.responds, dev: 'br-lan', state: 2, active: true }];
        raw = {
          ok: pretend.responds !== '',
          command: 'ping',
          code: pretend.responds !== '' ? 0 : 1,
          stdout: '',
          stderr: '',
          duration_ms: 10,
          timed_out: false,
        };
      } else if (`${object} ${method}` === 'uci changes') raw = { changes: {} };
      else if (`${object} ${method}` === 'milkflint.devices links') raw = { devices: pretend.links };
      else if (`${object} ${method}` === 'milkflint.devices forget') {
        const macs = params['macs'] as string[];
        pretend.forgot.push(macs);
        pretend.neighbors = pretend.neighbors.filter((n) => !macs.includes(n.mac));
        // studio-mac's lease is the pretend router's own: it can't be released here; the Apple TV is back
        raw = {
          neighbors: macs.length,
          released: 0,
          online: macs.filter((m) => m === '5c:e9:1e:00:00:a0' && pretend.tvBack),
          kept: macs.filter((m) => m === 'aa:00:00:00:01:20'),
        };
      } else {
        if (object === 'uci' && method !== 'get' && method !== 'changes') pretend.onUci?.(method);
        raw = answer('busy', object, method, params);
      }
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema === undefined ? raw : schema.parse(raw);
    },
  };
});

afterEach(async () => {
  await cleanup();
  pretend.neighbors = [];
  pretend.forgot = [];
  pretend.links = {};
  pretend.failNeighbors = false;
  pretend.roaming = false;
  pretend.checks = [];
  pretend.responds = '';
  growth.macOnWifi = false;
  growth.apDown = false;
  pretend.onUci = undefined;
  pretend.writes = [];
  pretend.tvBack = true;
  extraHosts.sections = [];
});

/** The TV's fixed address on Visitors, a guest network, beside its one on the main network. */
const TV_ON_GUEST: [string, Record<string, string | string[]>] = [
  'tv_guest',
  { name: 'lounge-apple-tv-4k', mac: ['5c:e9:1e:00:00:a0'], ip: '192.168.9.100' },
];

const TABLE = 'table[aria-label="Devices"]';
const rows = (): number => document.querySelectorAll(`${TABLE} tbody tr`).length;

async function draw(at = '#/clients'): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = at;
  const screen = await renderWithProviders(
    <TooltipProvider>
      <div style={{ width: 1200 }}>
        <ClientsPage />
      </div>
    </TooltipProvider>,
  );
  // (by its element: a sheet that's open already hides the page behind it from a screen reader)
  await vi.waitFor(() => {
    expect(document.querySelector(TABLE)).not.toBeNull();
  });
  return screen;
}

test('the list shows all, those on Wi-Fi, or those on a cable; an empty kind says so and leads back to all', async () => {
  const screen = await draw();
  const all = rows();
  const kinds = screen.getByRole('radiogroup', { name: 'Which devices' });
  await kinds.getByRole('radio', { name: 'Wi-Fi' }).click();
  await vi.waitFor(() => {
    expect(rows()).toBe(3);
  });
  expect(document.querySelectorAll(`${TABLE} tbody tr svg.lucide-wifi`)).toHaveLength(3);
  await expect.element(screen.getByText(`· 3 of ${String(all)}`)).toBeVisible();

  await kinds.getByRole('radio', { name: 'Wired' }).click();
  await expect.element(screen.getByText('No device is online on Ethernet right now.')).toBeVisible();
  await screen.getByRole('button', { name: 'Show all devices' }).click();
  await expect.element(kinds.getByRole('radio', { name: 'All' })).toBeChecked();
  expect(rows()).toBe(all);
});

test('a device on a cable shows its port’s speed; one now on Wi-Fi, or gone, isn’t put on the port it was on', async () => {
  const studio = 'aa:00:00:00:01:20';
  const link = { port: 'lan2', speed: 1000, shared: false };
  pretend.neighbors = [{ ip: '192.168.1.20', mac: studio, dev: 'br-lan', state: 2 }];
  // the last two: on Wi-Fi, and offline
  pretend.links = { [studio]: link, 'aa:bb:cc:00:00:02': link, '5c:e9:1e:00:00:a0': link };
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText('Wired · LAN 2')).toBeVisible();
  await expect.element(row.getByText('1 Gbit/s')).toBeVisible();
  // (each device also has a phone card, hidden at this width)
  const cells = [...document.querySelectorAll(`${TABLE} tbody td`)].map((td) => td.textContent);
  expect(cells.filter((t) => t === 'Wired · LAN 2')).toHaveLength(1);
  expect(cells.filter((t) => t === '1 Gbit/s')).toHaveLength(1);
});

const requestUrl = ([req]: Parameters<typeof fetch>): URL => new URL(req instanceof Request ? req.url : req, location.href);

test('a vendor is searchable without replacing the local device name or leaking a MAC to a lookup service', async () => {
  const requests = vi.spyOn(globalThis, 'fetch');
  try {
    const screen = await draw();
    const row = screen.getByRole('row').filter({ hasText: 'lounge-apple-tv-4k' });
    await expect.element(row.getByText('Apple, Inc.')).toBeVisible();
    await screen.getByRole('searchbox', { name: 'Search devices' }).fill('APPLE, INC.');
    await expect.element(row.getByText('5c:e9:1e:00:00:a0')).toBeVisible();
    await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
    const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
    await expect.element(sheet.getByText('Apple, Inc.')).toBeVisible();
    const urls = requests.mock.calls.map(requestUrl);
    const files = urls.filter((url) => url.pathname.includes('mac-vendors'));
    expect(files).toHaveLength(1);
    expect(files[0]?.origin).toBe(location.origin);
    expect(urls.some((url) => /5c[:-]?e9[:-]?1e/i.test(decodeURIComponent(url.href)))).toBe(false);
  } finally {
    requests.mockRestore();
  }
});

test('the device list and MAC search stay usable when the optional vendor list cannot load', async () => {
  const requests = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('', { status: 404 }));
  try {
    const screen = await draw();
    await vi.waitFor(() => {
      expect(screen.client.getQueryState(['mac-vendors'])?.status).toBe('error');
    });
    await screen.getByRole('searchbox', { name: 'Search devices' }).fill('5ce91e');
    const row = screen.getByRole('row').filter({ hasText: 'lounge-apple-tv-4k' });
    await expect.element(row.getByText('5c:e9:1e:00:00:a0')).toBeVisible();
    expect(row.getByText('Apple, Inc.').elements()).toHaveLength(0);
    expect(requests.mock.calls.map(requestUrl).filter((url) => url.pathname.includes('mac-vendors'))).toHaveLength(1);
  } finally {
    requests.mockRestore();
  }
});

test('a search by an IPv6 address, full or shortened, or a DUID with dashes shows what found the device', async () => {
  const screen = await draw();
  const search = screen.getByRole('searchbox', { name: 'Search devices' });
  await search.fill('2001:0db8:0001:0001:0000:0000:0000:0020');
  await vi.waitFor(() => {
    expect(rows()).toBe(1);
  });
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText('2001:db8:1:1::20')).toBeVisible();
  await row.getByRole('button', { name: 'Copy studio-mac IPv6 address' }).click();
  await expect.element(row.getByRole('button', { name: 'Copied studio-mac IPv6 address' })).toBeVisible();

  await search.fill('00-01-00-01-2A-3B-4C-5D');
  await expect.element(row.getByText('000100012a3b4c5daa0000000120')).toBeVisible();
  await expect.element(row.getByRole('button', { name: 'Copy studio-mac DUID' })).toBeVisible();
  expect(rows()).toBe(1);

  // by its IPv4 address the row already shows it: no line under it
  await search.fill('192.168.1.20');
  await expect.element(row.getByText('192.168.1.20')).toBeVisible();
  expect(row.getByText('000100012a3b4c5daa0000000120').elements()).toHaveLength(0);
});

test('a device’s sheet lists its IPv4 and IPv6 addresses, its MAC and its DUID, each with a copy button', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const sheet = screen.getByRole('dialog', { name: 'studio-mac' });
  await expect.element(sheet).toBeVisible();
  // the MAC is a row of its own, not under the name
  expect(sheet.getByText('aa:00:00:00:01:20').elements()).toHaveLength(1);
  for (const name of [
    'Copy IPv4 address',
    'Copy IPv6 address 2001:db8:1:1::20',
    'Copy IPv6 address fd00:1::20',
    'Copy MAC address',
    'Copy DUID',
  ])
    await expect.element(sheet.getByRole('button', { name })).toBeVisible();
  // the global address first
  const v6 = [...sheet.element().querySelectorAll('button[aria-label^="Copy IPv6 address"]')].map((b) =>
    b.getAttribute('aria-label'),
  );
  expect(v6).toEqual(['Copy IPv6 address 2001:db8:1:1::20', 'Copy IPv6 address fd00:1::20']);
  await sheet.getByRole('button', { name: 'Copy DUID' }).click();
  await expect.element(sheet.getByRole('button', { name: 'Copied DUID' })).toBeVisible();
});

test('a fixed address on a guest network beside the main network’s: its own section, named and copied from the first', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(sheet.getByRole('textbox', { name: 'Main network' })).toHaveValue('192.168.1.100');
  await sheet.getByRole('combobox', { name: 'Add an address on another network' }).click();
  // the guest networks by the names Guest Wi-Fi gives them
  for (const name of ['Visitors 192.168.9.0/24', 'Kids 192.168.10.0/24', 'Attic workshop and garden office 192.168.11.0/24'])
    await expect.element(screen.getByRole('option', { name })).toBeVisible();
  await screen.getByRole('option', { name: /Visitors/ }).click();
  const visitors = sheet.getByRole('textbox', { name: 'Visitors' });
  // the same host number as on the main network
  await expect.element(visitors).toHaveValue('192.168.9.100');
  await visitors.fill('10.0.0.5');
  await expect.element(sheet.getByText('Use an address on Visitors (192.168.9.0/24).')).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await visitors.fill('192.168.9.50');
  await sheet.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(pretend.writes.map((w) => w.method)).toEqual(['add', 'set', 'apply']);
  });
  // both with the DHCPv6 host ID odhcpd would take from the main network's address (…1.100 → 0x100)
  expect(pretend.writes[0]?.params).toEqual({
    config: 'dhcp',
    type: 'host',
    values: { mac: '5c:e9:1e:00:00:a0', name: 'lounge-apple-tv-4k', ip: '192.168.9.50', hostid: '100' },
  });
  expect(pretend.writes[1]?.params).toEqual({ config: 'dhcp', section: 'tv', values: { hostid: '100' } });
});

test('a device with a fixed address on two networks: both in its sheet, found by either, and both go when it’s removed', async () => {
  extraHosts.sections = [TV_ON_GUEST];
  pretend.tvBack = false;
  const screen = await draw();
  // the row shows the main network's; a search by the other finds it and says so
  await screen.getByRole('searchbox', { name: 'Search devices' }).fill('192.168.9.100');
  await vi.waitFor(() => {
    expect(rows()).toBe(1);
  });
  const row = screen.getByRole('row').filter({ hasText: 'lounge-apple-tv-4k' });
  await expect.element(row.getByText('Fixed address')).toBeVisible();
  await expect.element(row.getByRole('button', { name: 'Copy lounge-apple-tv-4k fixed address' })).toBeVisible();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(sheet.getByRole('textbox', { name: 'Main network' })).toHaveValue('192.168.1.100');
  await expect.element(sheet.getByRole('textbox', { name: 'Visitors' })).toHaveValue('192.168.9.100');
  await sheet.getByRole('button', { name: 'Remove device', exact: true }).click();
  const dialog = screen.getByRole('dialog', { name: 'Remove lounge-apple-tv-4k?' });
  await expect.element(dialog.getByText(/forgets its address lease and its name and 2 fixed addresses/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Remove' }).click();
  await vi.waitFor(() => {
    expect(
      pretend.writes.map((w) => `${w.method} ${typeof w.params['section'] === 'string' ? w.params['section'] : ''}`),
    ).toEqual(['delete tv', 'delete tv_guest', 'apply ']);
  });
  expect(pretend.forgot).toEqual([['5c:e9:1e:00:00:a0']]);
});

test('an offline device can be removed from its sheet; its name and fixed address go with it', async () => {
  // studio-mac answers now
  pretend.neighbors = [{ ip: '192.168.1.20', mac: 'aa:00:00:00:01:20', dev: 'br-lan', state: 0x02 }];
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await sheet.getByRole('button', { name: 'Remove device' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Remove lounge-apple-tv-4k?' });
  await expect.element(dialog.getByText(/forgets its address lease and its name and fixed address/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  // the sheet is still there; an online device has nothing to remove
  await expect.element(sheet).toBeVisible();
  await sheet.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const online = screen.getByRole('dialog', { name: 'studio-mac' });
  await expect.element(online).toBeVisible();
  expect(online.getByRole('button', { name: 'Remove device' }).elements()).toHaveLength(0);
});

test('a device that answers again by the time Remove is pressed keeps its name and fixed address', async () => {
  const saves: unknown[] = [];
  pretend.onUci = (method) => {
    saves.push(method);
  };
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  await screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' }).getByRole('button', { name: 'Remove device' }).click();
  await screen.getByRole('dialog', { name: 'Remove lounge-apple-tv-4k?' }).getByRole('button', { name: 'Remove' }).click();
  await vi.waitFor(() => {
    expect(pretend.forgot).toEqual([['5c:e9:1e:00:00:a0']]);
  });
  await expect.element(screen.getByText('Nothing removed')).toBeVisible();
  await expect.element(screen.getByText('1 is online again, so it stays.')).toBeVisible();
  // no UCI change was staged or applied
  expect(saves).toEqual([]);
});

test('offline devices nobody set up are removed all at once, listed first; one you named stays', async () => {
  // two that left long ago: the kernel keeps their entries (STALE) until a reboot
  pretend.neighbors = [
    { ip: '192.168.1.161', mac: '02:00:00:00:00:61', dev: 'br-lan', state: 0x04 },
    { ip: '192.168.1.162', mac: '02:00:00:00:00:62', dev: 'br-lan', state: 0x04 },
  ];
  const screen = await draw();
  await vi.waitFor(() => {
    expect(screen.getByText('192.168.1.162').elements().length).toBeGreaterThan(0);
  });
  const all = rows();
  await screen.getByRole('button', { name: 'Remove offline devices' }).click();
  // studio-mac (quiet, with a lease) and the two that left
  const dialog = screen.getByRole('dialog', { name: 'Remove 3 offline devices?' });
  await expect.element(dialog).toBeVisible();
  const listed = [...dialog.getByRole('list', { name: 'Devices to remove' }).element().querySelectorAll('li')].map(
    (li) => li.textContent,
  );
  expect(listed).toEqual(['studio-mac192.168.1.20', 'Unnamed device192.168.1.161', 'Unnamed device192.168.1.162']);
  // the Apple TV has a name and a fixed address
  await expect.element(dialog.getByText(/1 other stays: you gave it a name/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Remove' }).click();
  await vi.waitFor(() => {
    expect(pretend.forgot).toEqual([['aa:00:00:00:01:20', '02:00:00:00:00:61', '02:00:00:00:00:62']]);
  });
  // a lease the router kept: that device stays listed, and the toast says why
  await expect.element(screen.getByText('Removed 2 devices')).toBeVisible();
  await expect.element(screen.getByText(/couldn’t release one address lease/)).toBeVisible();
  await vi.waitFor(() => {
    expect(rows()).toBe(all - 2);
  });
});

test('#/clients/<MAC> opens on that device’s sheet; closed, the address is the page’s own', async () => {
  const screen = await draw('#/clients/5C:E9:1E:00:00:A0');
  await expect.element(screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' })).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await vi.waitFor(() => {
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(window.location.hash).toBe('#/clients');
  });
});

test('the address going to another device while a sheet is open: that device’s own sheet, not the first one’s values', async () => {
  const screen = await draw('#/clients/5C:E9:1E:00:00:A0');
  const name = screen.getByRole('textbox', { name: 'Name' });
  await expect.element(name).toHaveValue('lounge-apple-tv-4k');
  await name.fill('typed-for-the-tv');
  window.location.hash = '#/clients/aa:00:00:00:01:20';
  await expect.element(screen.getByRole('dialog', { name: 'studio-mac' })).toBeVisible();
  await expect.element(name).toHaveValue('studio-mac');
});

test('#/clients/<MAC> of a device that’s gone is just the list', async () => {
  const screen = await draw('#/clients/00:00:5e:00:53:99');
  await expect.element(screen.getByRole('table', { name: 'Devices' })).toBeVisible();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});

const TV = '5c:e9:1e:00:00:a0';
const STUDIO = 'aa:00:00:00:01:20';
const stale = { ip: '192.168.1.20', mac: STUDIO, dev: 'br-lan', state: 4 };
const wire = { port: 'lan2', speed: 1000, shared: true, recent: true };

test('a stale neighbour with bridge traffic, then Wi-Fi, then cable again stays one device across live refreshes', async () => {
  extraHosts.sections = [['pc', { name: 'Workstation', mac: 'AA-00-00-00-01-20', ip: stale.ip }]];
  pretend.neighbors = [{ ...stale, active: true }];
  pretend.links = { [STUDIO]: wire };
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: 'Workstation' });
  await expect.element(row.getByText('Wired · LAN 2')).toBeVisible();
  expect(row.elements()).toHaveLength(1);
  await row.getByRole('button', { name: 'Edit Workstation' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Workstation' });
  await expect.element(sheet.getByText('Wired · LAN 2')).toBeVisible();
  await sheet.getByRole('textbox', { name: 'Name', exact: true }).fill('my-pc');
  growth.macOnWifi = true;
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText('Wi-Fi · brightwater-visitors')).toBeVisible();
  expect(sheet.getByText('Wired · LAN 2').elements()).toHaveLength(0);
  await expect.element(sheet.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue('my-pc');
  growth.macOnWifi = false;
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText('Wired · LAN 2')).toBeVisible();
  expect(sheet.getByRole('button', { name: 'Remove device' }).elements()).toHaveLength(0);
  pretend.links = {};
  pretend.neighbors = [{ ...stale, active: false }];
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText('Offline', { exact: true })).toBeVisible();
  expect(pretend.checks).toEqual([]);
  await sheet.getByRole('button', { name: 'Cancel' }).click();
  expect(pretend.writes).toEqual([]);
});

test('a saved address is not proof of life and a failed neighbour read is not permission to remove', async () => {
  pretend.failNeighbors = true;
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const panel = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(panel.getByText('Status unavailable')).toBeVisible();
  expect(panel.getByRole('button', { name: 'Remove device' }).elements()).toHaveLength(0);
  pretend.failNeighbors = false;
  await refreshDevices(screen.client);
  await expect.element(panel.getByText('Offline', { exact: true })).toBeVisible();
  await expect.element(panel.getByRole('button', { name: 'Remove device' })).toBeVisible();
  expect(pretend.forgot).toEqual([]);
});

test('a partial Wi-Fi read keeps the other access point and does not invent a cable for the missing station', async () => {
  growth.apDown = true;
  pretend.neighbors = [{ ...stale, state: 2 }];
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText('Online · connection unknown')).toBeVisible();
  const kinds = screen.getByRole('radiogroup', { name: 'Which devices' });
  await kinds.getByRole('radio', { name: 'Wired' }).click();
  await expect.element(screen.getByText('No device is online on Ethernet right now.')).toBeVisible();
  await kinds.getByRole('radio', { name: 'Wi-Fi' }).click();
  await vi.waitFor(() => {
    expect(rows()).toBe(1);
  });
  growth.apDown = false;
  growth.macOnWifi = true;
  await refreshDevices(screen.client);
  await vi.waitFor(() => {
    expect(rows()).toBe(4);
  });
  await expect.element(row.getByText('Wi-Fi · brightwater-visitors')).toBeVisible();
});

test('a recent shared Ethernet port works without ARP, but a historic link or a lease alone does not', async () => {
  pretend.links = { [STUDIO]: wire, [TV]: { ...wire, recent: false } };
  const list = await loadClients();
  expect(list.devices.find((d) => d.mac === STUDIO)).toMatchObject({ online: true, wired: wire });
  expect(list.devices.find((d) => d.mac === TV)).toMatchObject({ online: false, wired: undefined });
  pretend.links = {};
  expect((await loadClients()).devices.find((d) => d.mac === STUDIO)?.online).toBe(false);
});

test('a device behind a repeater that uses its own MAC says so, in the list and its panel, and counts as Wi-Fi', async () => {
  const repeater = '02:aa:01:00:00:77';
  pretend.neighbors = [
    { ip: '192.168.1.20', mac: repeater, dev: 'br-lan', state: 2, active: true, answered: 0, via_wifi: true },
    { ip: '192.168.1.77', mac: repeater, dev: 'br-lan', state: 2, active: true, answered: 0, via_wifi: true },
  ];
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText(`Through ${repeater}`)).toBeVisible();
  await expect.element(row.getByText('192.168.1.20')).toBeVisible();
  await screen.getByRole('radio', { name: 'Wired' }).click();
  await expect.element(row).not.toBeInTheDocument();
  await screen.getByRole('radio', { name: 'Wi-Fi' }).click();
  await row.getByRole('button', { name: 'Edit studio-mac' }).click();
  const sheet = screen.getByRole('dialog', { name: 'studio-mac' });
  await expect.element(sheet.getByText(/puts its own MAC address on the devices behind it/)).toBeVisible();
});

test('a MAC learned on a radio is not wired while its station record is missing', async () => {
  pretend.neighbors = [{ ...stale, active: true, via_wifi: true }];
  const screen = await draw();
  const row = screen.getByRole('row').filter({ hasText: 'studio-mac' });
  await expect.element(row.getByText('Online · connection unknown')).toBeVisible();
  expect(row.element().querySelector('svg.lucide-cable')).toBeNull();
  growth.macOnWifi = true;
  await refreshDevices(screen.client);
  await expect.element(row.getByText('Wi-Fi · brightwater-visitors')).toBeVisible();
  expect(row.elements()).toHaveLength(1);
});

test('while roaming the most recent association wins over a later read from the old radio and an old cable', async () => {
  pretend.roaming = true;
  pretend.links = { [STUDIO]: wire };
  const { devices } = await loadClients();
  const matches = devices.filter((d) => d.mac === STUDIO);
  expect(matches).toHaveLength(1);
  expect(matches[0]).toMatchObject({ online: true, wired: undefined, wifi: { connected: 2 } });
});

test.each([TV, STUDIO, ''])('check one local address on demand and match the replying MAC (%s)', async (mac) => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  expect(pretend.checks).toEqual([]);
  pretend.responds = mac;
  await sheet.getByRole('button', { name: 'Check connection' }).click();
  await vi.waitFor(() => {
    expect(pretend.checks).toEqual([{ device: 'br-lan', host: '192.168.1.100', family: 'ipv4', count: 1, timeout: 1, size: 0 }]);
  });
  if (mac === TV) await expect.element(sheet.getByText('Wired', { exact: true })).toBeVisible();
  else {
    await expect.element(sheet.getByText(mac !== '' ? /responding on another MAC/ : /No reply yet/)).toBeVisible();
    await expect.element(sheet.getByText('Offline', { exact: true })).toBeVisible();
  }
  expect(pretend.writes).toEqual([]);
});

test('move the selected reservation to a known device, retaining both names and the other VLAN', async () => {
  extraHosts.sections = [TV_ON_GUEST];
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await sheet.getByRole('button', { name: 'Move reservation for 192.168.9.100' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Move reservation' });
  const picker = dialog.getByRole('combobox', { name: 'New device' });
  await picker.fill('studio-mac');
  await dialog.getByRole('option', { name: /studio-mac/ }).click();
  await expect.element(dialog.getByText(/Reserve 192.168.9.100 for studio-mac/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Move & apply' }).click();
  await vi.waitFor(() => {
    expect(pretend.writes.at(-1)?.method).toBe('apply');
  });
  expect(pretend.writes.slice(0, -1).map((w) => w.method)).toEqual(['delete', 'add']);
  expect(pretend.writes[0]?.params).toMatchObject({ config: 'dhcp', section: 'tv_guest' });
  expect(pretend.writes[1]?.params).toMatchObject({ config: 'dhcp', type: 'host', values: { ip: '192.168.9.100', mac: STUDIO } });
  expect(pretend.forgot).toEqual([]);
});

test('a reservation still moves when its old device drops off just before the click', async () => {
  extraHosts.sections = [TV_ON_GUEST];
  pretend.neighbors = [{ ip: '192.168.9.100', mac: TV, dev: 'br-guest', state: 2, active: true }];
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await sheet.getByRole('button', { name: 'Move reservation for 192.168.9.100' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Move reservation' });
  await dialog.getByRole('button', { name: 'Enter MAC address' }).click();
  await dialog.getByRole('textbox', { name: 'MAC address' }).fill(STUDIO);
  await expect.element(dialog.getByText(/old device/)).toBeVisible();
  pretend.neighbors = [];
  await dialog.getByRole('button', { name: 'Move & apply' }).click();
  await expect.element(dialog).not.toBeInTheDocument();
  await vi.waitFor(() => {
    expect(pretend.writes.map((w) => w.method)).toEqual(['delete', 'add', 'apply']);
  });
});

test('a manual move checks a typed MAC, Cancel writes nothing, and a conflicting edit in LuCI cancels the apply', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  const move = sheet.getByRole('button', { name: 'Move reservation for 192.168.1.100' });
  await move.click();
  const dialog = screen.getByRole('dialog', { name: 'Move reservation' });
  await dialog.getByRole('button', { name: 'Enter MAC address' }).click();
  const typed = dialog.getByRole('textbox', { name: 'MAC address' });
  await typed.fill('ff:ff:ff:ff:ff:ff');
  const save = dialog.getByRole('button', { name: 'Move & apply' });
  await expect.element(save).toBeDisabled();
  await typed.fill(TV.toUpperCase());
  await expect.element(dialog.getByText('Choose a different MAC address.')).toBeVisible();
  await typed.fill('02-AA-01-00-00-11');
  await expect.element(save).toBeEnabled();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(sheet).toBeVisible();
  expect(pretend.writes).toEqual([]);
  await move.click();
  await dialog.getByRole('button', { name: 'Enter MAC address' }).click();
  await typed.fill('02-AA-01-00-00-11');
  extraHosts.sections = [['newhost', { mac: '02:aa:01:00:00:11', ip: '192.168.1.135' }]];
  await save.click();
  await expect.element(dialog.getByText(/Addresses changed while you were editing/)).toBeVisible();
  expect(pretend.writes).toEqual([]);
  expect(pretend.forgot).toEqual([]);
});

test('remove just the reservation, with a chance to undo, leaving the device and its name in place', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  const remove = sheet.getByRole('button', { name: 'Remove the address on Main network' });
  await remove.click();
  const toggle = sheet.getByRole('switch', { name: /Always give it the same address/ });
  await expect.element(toggle).not.toBeChecked();
  await expect.element(sheet.getByText(/Saving releases/)).toBeVisible();
  await toggle.click();
  await expect.element(sheet.getByRole('textbox', { name: 'Main network' })).toHaveValue('192.168.1.100');
  expect(pretend.writes).toEqual([]);
  await remove.click();
  await sheet.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(pretend.writes.at(-1)?.method).toBe('apply');
  });
  expect(pretend.writes.map((w) => w.method)).toEqual(['delete', 'apply']);
  expect(pretend.writes[0]?.params).toMatchObject({ config: 'dhcp', section: 'tv', options: ['ip'] });
  expect(pretend.forgot).toEqual([]);
});

test('saving a name cannot erase a reservation added in another tab while the sheet was open', async () => {
  const screen = await draw('#/clients/' + TV);
  const sheet = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  const name = sheet.getByRole('textbox', { name: 'Name', exact: true });
  await name.fill('new-name');
  extraHosts.sections = [TV_ON_GUEST];
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText(/Addresses changed while you were editing/)).toBeVisible();
  await expect.element(name).toHaveValue('new-name');
  await expect.element(sheet.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  expect(sheet.getByRole('button', { name: 'Remove device' }).elements()).toHaveLength(0);
  expect(pretend.writes).toEqual([]);
});

test('a pending removal cannot proceed when the client rejoins on Wi-Fi', async () => {
  const screen = await draw('#/clients/' + STUDIO);
  const sheet = screen.getByRole('dialog', { name: 'studio-mac' });
  await sheet.getByRole('button', { name: 'Remove device' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Remove studio-mac?' });
  await expect.element(dialog).toBeVisible();
  growth.macOnWifi = true;
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText('Wi-Fi · brightwater-visitors')).toBeVisible();
  expect(dialog.elements()).toHaveLength(0);
  growth.macOnWifi = false;
  await refreshDevices(screen.client);
  await expect.element(sheet.getByText('Offline', { exact: true })).toBeVisible();
  expect(dialog.elements()).toHaveLength(0);
  expect(pretend.forgot).toEqual([]);
});

test('bulk removal drops returning Wi-Fi clients, without adding other devices or running on a failed read', async () => {
  pretend.neighbors = [{ ip: '192.168.1.161', mac: '02:00:00:00:00:61', dev: 'br-lan', state: 4 }];
  const screen = await draw();
  await screen.getByRole('button', { name: 'Remove offline devices' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'Remove 2 offline devices?' })).toBeVisible();
  growth.macOnWifi = true;
  await refreshDevices(screen.client);
  const list = screen.getByRole('list', { name: 'Devices to remove' });
  await expect.element(list).toHaveTextContent('Unnamed device192.168.1.161');
  growth.macOnWifi = false;
  pretend.failNeighbors = true;
  await refreshDevices(screen.client);
  await vi.waitFor(() => {
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
  expect(pretend.forgot).toEqual([]);
});
