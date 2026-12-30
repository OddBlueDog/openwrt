// Internet over USB: a modem saved on the Internet page with its PIN going to
// the router alone, what a SIM's state says, a second connection from
// Multi-WAN, and Home's line.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import type * as Uci from '@/lib/api/uci';
import type * as Ubus from '@/lib/ubus';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InternetTile } from '@/features/dashboard/tiles';
import { InternetPage } from '@/features/internet/page';
import { UsbBackupCard } from '@/features/usb-internet/backup-card';
import { dashboard } from './fixtures';
import { renderWithProviders } from './render';

const router = vi.hoisted(
  (): { status: unknown; saved: unknown[]; asked: unknown[]; refuses: boolean; carrying: string[]; looked: number } => ({
    status: undefined,
    saved: [],
    asked: [],
    /** connect fails */
    refuses: false,
    /** Multi-WAN's links with traffic, and how often they were asked for */
    carrying: [],
    looked: 0,
  }),
);

const modem = (over: Record<string, unknown> = {}): unknown => ({
  kind: 'qmi',
  name: 'RM520N-GL',
  device: '/dev/cdc-wdm0',
  shared: false,
  modem: {
    sim: 'ready',
    tries: null,
    pin: 'unset',
    busy: false,
    carrier: 'EE',
    network: '5G',
    band: 78,
    roaming: false,
    rsrp: -84,
    rsrq: -9,
    sinr: 14,
    ...over,
  },
});

const cabled: Record<string, unknown> = {
  wan: { '.name': 'wan', '.type': 'interface', proto: 'dhcp', device: 'eth1' },
  wan6: { '.name': 'wan6', '.type': 'interface', proto: 'dhcpv6', device: 'eth1' },
};
const cabledZone = { outside: { '.name': 'outside', '.type': 'zone', name: 'wan', network: ['wan', 'wan6'] } };
const backup = {
  '.name': 'wan_usb',
  '.type': 'interface',
  proto: 'qmi',
  device: '/dev/cdc-wdm0',
  apn: 'everywhere',
  mf_usb: '1',
};

const configs: Record<string, unknown> = {
  network: cabled,
  firewall: cabledZone,
};

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      if (object === 'uci') return Promise.resolve(schema.parse({ values: configs[String(params['config'])] ?? {} }));
      if (object === 'network.interface') return Promise.resolve(schema.parse({ interface: [] }));
      if (object === 'milkflint.usbinternet') {
        if (method === 'connect') {
          router.asked.push(params);
          if (router.refuses) return Promise.reject(new Error('it didn’t answer'));
        }
        return Promise.resolve(schema.parse(router.status));
      }
      if (object === 'mwan3') {
        router.looked += 1;
        const mf_ipv4 = router.carrying.map((name) => ({ interface: name, percent: 100 / router.carrying.length }));
        return Promise.resolve(schema.parse({ policies: { ipv4: { mf_ipv4 } } }));
      }
      return Promise.reject(new real.UbusError(object, method, real.UbusStatus.permissionDenied, -32000));
    },
  };
});

vi.mock('@/lib/api/uci', async (importOriginal) => ({
  ...(await importOriginal<typeof Uci>()),
  applyChanges: (changes: unknown[]) => {
    router.saved.push(...changes);
    return Promise.resolve({ nothingChanged: false });
  },
}));

beforeEach(() => {
  router.status = modem();
  router.saved = [];
  router.asked = [];
  router.refuses = false;
  router.carrying = [];
  router.looked = 0;
  configs['network'] = cabled;
  configs['firewall'] = cabledZone;
});
afterEach(async () => {
  await cleanup();
});

test('a modem is saved as the connection, and its PIN goes to the router and nowhere else', async () => {
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetPage />
    </TooltipProvider>,
    { path: '/internet' },
  );
  await screen.getByRole('combobox', { name: 'Connection type' }).click();
  await screen.getByRole('option', { name: 'USB modem or phone' }).click();
  await expect.element(screen.getByText('EE · 5G band 78')).toBeVisible();
  await expect.element(screen.getByText(/RSRP -84 dBm/)).toBeVisible();
  await expect.element(screen.getByRole('switch', { name: 'Data roaming' })).toHaveAttribute('aria-checked', 'false');
  await screen.getByRole('textbox', { name: 'APN', exact: true }).fill('everywhere');
  await screen.getByLabelText('SIM PIN').fill('1234');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(router.asked).toEqual([{ pin: '1234' }]);
  });
  expect(JSON.stringify(router.saved)).toContain('"proto":"qmi"');
  expect(JSON.stringify(router.saved)).not.toContain('1234');
});

test('the last PIN try waits to be confirmed', async () => {
  router.status = modem({ sim: 'pin', tries: 1, pin: 'lasttry' });
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('button', { name: 'Use a USB modem or tethered phone' }).click();
  await expect.element(screen.getByText('1 try left')).toBeVisible();
  expect(router.asked).toEqual([]);
  await screen.getByRole('button', { name: 'Try the saved PIN' }).click();
  await vi.waitFor(() => {
    expect(router.asked).toEqual([{ confirm: true }]);
  });
});

test('a phone as a second connection needs nothing typed', async () => {
  router.status = { kind: 'iphone', name: 'iPhone', device: 'eth2', shared: false, modem: null };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('button', { name: 'Use a USB modem or tethered phone' }).click();
  await expect.element(screen.getByText(/tap Trust/)).toBeVisible();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(JSON.stringify(router.saved)).toContain('"name":"wan_usb"');
  });
  expect(router.asked).toEqual([]);
});

test('a modem saved as the backup can be changed to the phone that’s plugged in now', async () => {
  configs['network'] = { ...cabled, wan_usb: backup };
  router.status = { kind: 'phone', name: 'Pixel', device: 'usb0', shared: false, modem: null };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('button', { name: 'Edit' }).click();
  await screen.getByRole('button', { name: 'Use it' }).click();
  await expect.element(screen.getByRole('textbox', { name: 'APN', exact: true })).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(JSON.stringify(router.saved)).toContain('"proto":"dhcp"');
  });
  expect(JSON.stringify(router.saved)).toContain('"device":"usb0"');
});

test('a modem that doesn’t connect after a save is said on the card, and nothing’s wrong with an APN not typed yet', async () => {
  router.refuses = true;
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('button', { name: 'Use a USB modem or tethered phone' }).click();
  await expect.element(screen.getByRole('textbox', { name: 'APN', exact: true })).toBeVisible();
  await expect.element(screen.getByText('Enter the APN.')).not.toBeInTheDocument();
  configs['network'] = { ...cabled, wan_usb: backup };
  await screen.getByRole('textbox', { name: 'APN', exact: true }).fill('everywhere');
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await expect.element(screen.getByText('The modem couldn’t be connected: it didn’t answer')).toBeVisible();
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
});

test('an iPhone is named once, with what to do on an iPhone alone', async () => {
  configs['network'] = { ...cabled, wan_usb: { ...backup, proto: 'dhcp', device: 'eth2' } };
  router.status = { kind: 'iphone', name: 'iPhone', device: 'eth2', shared: false, modem: null };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await expect.element(screen.getByText(/turn on Personal Hotspot/)).toBeVisible();
  await expect.element(screen.getByText(/set Wired Accessories to Always Allow/)).toBeVisible();
  expect(screen.getByText('iPhone', { exact: true }).elements()).toHaveLength(1);
  expect(screen.getByText(/Android/).elements()).toHaveLength(0);
});

test('nothing plugged in yet: both kinds of phone, and how each reconnects by itself', async () => {
  router.status = { kind: 'none', name: '', device: '', shared: false, modem: null };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await screen.getByRole('button', { name: 'Use a USB modem or tethered phone' }).click();
  for (const text of [
    /turn on USB tethering/,
    /turn on Personal Hotspot/,
    /set Default USB configuration/,
    /set Wired Accessories/,
  ])
    await expect.element(screen.getByText(text)).toBeVisible();
});

test.each([
  [false, true],
  [true, false],
])('a second connection that is a Multi-WAN link (%s) is told to be added as one (%s)', async (inUse, told) => {
  configs['network'] = { ...cabled, wan_usb: backup };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={inUse} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await expect.element(screen.getByText(/Set up as a second connection\./)).toBeVisible();
  expect(screen.getByText(/Add it as a link below/).elements()).toHaveLength(told ? 1 : 0);
});

test('with the USB port as the main connection, a second one left on it can only be removed', async () => {
  configs['network'] = { wan: { ...backup, '.name': 'wan' }, wan_usb: backup };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <UsbBackupCard inUse={false} />
    </TooltipProvider>,
    { path: '/multi-wan' },
  );
  await expect.element(screen.getByRole('button', { name: 'Edit' })).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Remove' }).click();
  await vi.waitFor(() => {
    expect(router.saved).toContainEqual({ op: 'delete', config: 'network', section: 'wan_usb' });
  });
});

test.each([
  ['a modem', { ...backup, '.name': 'wan' }, 'wwan0'],
  ['a phone', { '.name': 'wan', '.type': 'interface', proto: 'dhcp', device: 'usb0', mf_usb: '1' }, 'usb0'],
])('with %s as the main connection, its tab names that device and not the cable’s port', async (_, wan, device) => {
  configs['network'] = {
    wan,
    wan2: { '.name': 'wan2', '.type': 'interface', proto: 'dhcp', device: 'lan1' },
  };
  configs['firewall'] = { outside: { '.name': 'outside', '.type': 'zone', name: 'wan', network: ['wan', 'wan2'] } };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetPage />
    </TooltipProvider>,
    { path: '/internet' },
  );
  await expect.element(screen.getByRole('tab', { name: /lan1/ })).toBeVisible();
  await expect.element(screen.getByRole('tab', { selected: true })).toHaveTextContent(`WAN${device}`);
});

test.each([
  [['wan_usb_4'], true],
  [['wan', 'wan_usb_4'], false],
  [['wan'], false],
])('Home with traffic on %j: on the backup %s', async (carrying, said) => {
  router.carrying = carrying;
  const d = dashboard('busy');
  if (d.wan === undefined) throw new Error('a router has a WAN');
  const wanUsb = { ...d.wan, interface: 'wan_usb', proto: 'qmi' };
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetTile d={{ ...d, wanUsb }} ap={false} />
    </TooltipProvider>,
    { path: '/' },
  );
  if (said) await expect.element(screen.getByText(/On the backup · EE/)).toBeVisible();
  else {
    await vi.waitFor(() => {
      expect(router.looked).toBeGreaterThan(0);
    });
    await expect.element(screen.getByText(/On the backup/)).not.toBeInTheDocument();
  }
});

test('Home says the modem’s network and signal', async () => {
  const d = dashboard('busy');
  if (d.wan === undefined) throw new Error('a router has a WAN');
  const screen = await renderWithProviders(
    <TooltipProvider>
      <InternetTile d={{ ...d, wan: { ...d.wan, proto: 'qmi' } }} ap={false} />
    </TooltipProvider>,
    { path: '/' },
  );
  await expect.element(screen.getByText('EE · 5G band 78 · Good signal')).toBeVisible();
});
