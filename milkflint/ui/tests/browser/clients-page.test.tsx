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
import { extraHosts } from './router';

/** The neighbour table (devices that left linger in it), and what forget was asked. */
const pretend = vi.hoisted(() => ({
  neighbors: [] as { ip: string; mac: string; dev: string; state: number }[],
  forgot: [] as string[][],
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
      if (`${object} ${method}` === 'milkflint neighbors') raw = { neighbors: pretend.neighbors };
      else if (`${object} ${method}` === 'uci changes') raw = { changes: {} };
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
  await sheet.getByRole('button', { name: 'Remove', exact: true }).click();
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
  await sheet.getByRole('button', { name: 'Remove' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Remove lounge-apple-tv-4k?' });
  await expect.element(dialog.getByText(/forgets its address lease and its name and fixed address/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  // the sheet is still there; an online device has nothing to remove
  await expect.element(sheet).toBeVisible();
  await sheet.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const online = screen.getByRole('dialog', { name: 'studio-mac' });
  await expect.element(online).toBeVisible();
  expect(online.getByRole('button', { name: 'Remove' }).elements()).toHaveLength(0);
});

test('a device that answers again by the time Remove is pressed keeps its name and fixed address', async () => {
  const saves: unknown[] = [];
  pretend.onUci = (method) => {
    saves.push(method);
  };
  const screen = await draw();
  await screen.getByRole('button', { name: 'Edit lounge-apple-tv-4k' }).click();
  await screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' }).getByRole('button', { name: 'Remove' }).click();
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
