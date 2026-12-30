// Extra Wi-Fi passwords by subnet against a pretend router: a password added
// from Networks & radios says what saving does and writes the wifi-vlan, the
// wifi-station and WPA2 on the name in one save; a password used twice can't
// be saved; a subnet's sheet shows only its own and leaves the others; WED
// stops it; and a device on an extra password is in the access point's
// stations, with the subnet it's on.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { PasswordsCard } from '@/features/ppsk/passwords-card';
import { SubnetPasswords } from '@/features/ppsk/subnet-passwords';
import { getAccessPoints } from '@/lib/api/wireless';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const WIRELESS_STATUS = {
  radio0: {
    up: true,
    interfaces: [
      {
        ifname: 'phy0-ap0',
        config: { mode: 'ap', ssid: 'Home', network: ['lan'] },
        vlans: [{ ifname: 'phy0-ap0-net1', config: { network: ['net1'] } }],
      },
    ],
  },
};
const STATIONS: Record<string, unknown[]> = {
  'phy0-ap0': [{ mac: 'AA:BB:CC:00:00:01' }],
  'phy0-ap0-net1': [{ mac: 'AA:BB:CC:00:00:02' }],
};

interface MockSection {
  '.type': string;
  '.name': string;
  '.anonymous': boolean;
  '.index': number;
  [k: string]: unknown;
}

type Configs = Map<string, Map<string, MockSection>>;

const router = vi.hoisted(() => ({ configs: new Map() as Configs, staged: new Map() as Configs, down: false }));

function clone(src: Configs): Configs {
  return new Map([...src].map(([cfg, secs]) => [cfg, new Map([...secs].map(([k, v]) => [k, { ...v }]))]));
}

const str = (params: Record<string, unknown>, key: string, fallback = ''): string => {
  const v = params[key];
  return typeof v === 'string' ? v : fallback;
};

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown> = {}, schema?: { parse: (v: unknown) => unknown }) => {
      const parse = (v: unknown): unknown => (schema === undefined ? v : schema.parse(v));
      switch (`${object}.${method}`) {
        case 'uci.get': {
          if (router.down) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.timeout));
          const secs = router.configs.get(str(params, 'config'));
          if (secs === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
          return Promise.resolve(parse({ values: Object.fromEntries(secs) }));
        }
        case 'uci.changes':
          return Promise.resolve(parse({ changes: {} }));
        case 'luci-rpc.getWirelessDevices':
          return Promise.resolve(parse(WIRELESS_STATUS));
        case 'iwinfo.info':
          return Promise.resolve(parse({}));
        case 'iwinfo.assoclist':
          return Promise.resolve(parse({ results: STATIONS[str(params, 'device')] ?? [] }));
        default:
          return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
      }
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      const cfg = str(params, 'config');
      const secs = router.staged.get(cfg) ?? new Map<string, MockSection>();
      router.staged.set(cfg, secs);
      switch (`${object}.${method}`) {
        case 'uci.revert':
          router.staged = clone(router.configs);
          break;
        case 'uci.add': {
          const name = str(params, 'name', `cfg${String(secs.size)}`);
          const values = (params['values'] ?? {}) as Record<string, unknown>;
          secs.set(name, { '.type': str(params, 'type'), '.name': name, '.anonymous': false, '.index': secs.size, ...values });
          break;
        }
        case 'uci.set': {
          const cur = secs.get(str(params, 'section'));
          if (cur !== undefined) secs.set(cur['.name'], { ...cur, ...((params['values'] ?? {}) as Record<string, unknown>) });
          break;
        }
        case 'uci.delete': {
          const name = str(params, 'section');
          const options = params['options'] as string[] | undefined;
          const cur = secs.get(name);
          // as uci: a section that isn't there (deleted twice, say) can't be deleted
          if (cur === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
          if (options === undefined) secs.delete(name);
          else secs.set(name, Object.fromEntries(Object.entries(cur).filter(([k]) => !options.includes(k))) as MockSection);
          break;
        }
        case 'uci.apply':
          router.configs = clone(router.staged);
          break;
      }
      return Promise.resolve();
    },
  };
});

function sections(list: [string, string, Record<string, unknown>][]): Map<string, MockSection> {
  return new Map(
    list.map(([type, name, values], i) => [name, { '.type': type, '.name': name, '.anonymous': false, '.index': i, ...values }]),
  );
}

beforeEach(() => {
  router.down = false;
  router.configs = new Map([
    [
      'network',
      sections([
        ['interface', 'lan', { device: 'br-lan', proto: 'static' }],
        ['interface', 'net1', { device: 'br-net1', proto: 'static' }],
        ['interface', 'net2', { device: 'br-net2', proto: 'static' }],
      ]),
    ],
    [
      'wireless',
      sections([
        ['wifi-device', 'radio0', { band: '2g' }],
        ['wifi-device', 'radio1', { band: '5g' }],
        [
          'wifi-iface',
          'default_radio0',
          { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home', encryption: 'sae-mixed', key: 'main password' },
        ],
        [
          'wifi-iface',
          'default_radio1',
          { device: 'radio1', mode: 'ap', network: ['lan'], ssid: 'Home', encryption: 'sae-mixed', key: 'main password' },
        ],
      ]),
    ],
    [
      'milkflint',
      sections([
        ['vlan_network', 'net1', { label: 'Cameras' }],
        ['vlan_network', 'net2', { label: 'Work' }],
      ]),
    ],
  ]);
  router.staged = clone(router.configs);
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

const wifi = (name: string): MockSection | undefined => router.configs.get('wireless')?.get(name);

async function card(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <PasswordsCard unsaved={false} />
    </TooltipProvider>,
    { path: '/wifi' },
  );
}

test('a password for a subnet: what saving does, then one save writes it all', async () => {
  const screen = await card();
  await expect.element(screen.getByText('No extra passwords')).toBeVisible();
  await screen.getByRole('button', { name: 'Set up Home' }).click();
  const sheet = page.getByRole('dialog', { name: 'Extra passwords by subnet' });
  await expect.element(sheet).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await sheet.getByRole('button', { name: 'Add a password' }).click();
  // made up already, and never the main one
  const field = sheet.getByLabelText('Password', { exact: true });
  await vi.waitFor(() => {
    const made = field.element().getAttribute('value') ?? '';
    expect(made).toMatch(/^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/);
  });
  await expect.element(sheet.getByText('This Wi-Fi name will use WPA2.', { exact: false })).toBeVisible();
  await expect.element(sheet.getByText('Wi-Fi restarts on 2.4 GHz and 5 GHz', { exact: false })).toBeVisible();
  await field.fill('main password');
  await expect.element(sheet.getByText('already used on this Wi-Fi name', { exact: false }).first()).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
  await field.fill('camera password');
  // a code scanned now would be refused
  expect(sheet.getByRole('button', { name: /QR code/ }).query()).toBeNull();
  await sheet.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(wifi('ppsk_net1_2')).toMatchObject({ '.type': 'wifi-station', key: 'camera password', vid: '1' });
  });
  expect(wifi('ppsk_net1_1')).toMatchObject({ '.type': 'wifi-vlan', network: ['net1'], name: 'net1' });
  expect(wifi('default_radio0')).toMatchObject({ encryption: 'psk2+ccmp', ieee80211w: '1' });
  await expect.element(screen.getByText('1 extra password')).toBeVisible();
  await screen.getByRole('button', { name: 'Edit Home' }).click();
  await expect.element(sheet.getByRole('group', { name: 'Password 1, Cameras' })).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: /QR code/ })).toBeVisible();
});

test('a band that got the name since: the card says the passwords aren’t on it yet', async () => {
  const add = (type: string, name: string, values: Record<string, unknown>): void => {
    router.configs.get('wireless')?.set(name, { '.type': type, '.name': name, '.anonymous': false, '.index': 9, ...values });
  };
  add('wifi-vlan', 'ppsk_net1_1', { iface: ['default_radio0'], name: 'net1', vid: '1', network: ['net1'] });
  add('wifi-station', 'ppsk_net1_2', { iface: ['default_radio0'], vid: '1', key: 'camera password' });
  router.staged = clone(router.configs);
  const screen = await card();
  await expect.element(screen.getByText('Not on 5 GHz yet', { exact: false })).toBeVisible();
  await screen.getByRole('button', { name: 'Edit Home' }).click();
  await page.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(wifi('ppsk_net1_2')).toMatchObject({ iface: ['default_radio0', 'default_radio1'] });
  });
  await expect.element(screen.getByText('Not on 5 GHz yet', { exact: false })).not.toBeInTheDocument();
});

test('a router that doesn’t answer: the error, and Try again', async () => {
  router.down = true;
  const screen = await card();
  await expect.element(screen.getByRole('button', { name: 'Try again' })).toBeVisible();
  router.down = false;
  await screen.getByRole('button', { name: 'Try again' }).click();
  await expect.element(screen.getByText('No extra passwords')).toBeVisible();
});

test('a subnet sees only its own passwords and keeps the others', async () => {
  const add = (type: string, name: string, values: Record<string, unknown>): void => {
    router.configs.get('wireless')?.set(name, { '.type': type, '.name': name, '.anonymous': false, '.index': 9, ...values });
  };
  const iface = ['default_radio0', 'default_radio1'];
  add('wifi-vlan', 'ppsk_net1_1', { iface, name: 'net1', vid: '1', network: ['net1'] });
  add('wifi-station', 'ppsk_net1_2', { iface, vid: '1', key: 'camera password' });
  router.staged = clone(router.configs);
  const screen = await renderWithProviders(
    <TooltipProvider>
      <SubnetPasswords net="net2" isNew={false} />
    </TooltipProvider>,
    { path: '/subnets' },
  );
  await screen.getByRole('button', { name: 'Extra password on Home' }).click();
  const sheet = page.getByRole('dialog', { name: 'Extra password on Home' });
  expect(sheet.getByLabelText('Password', { exact: true }).query()).toBeNull();
  await sheet.getByRole('button', { name: 'Add a password' }).click();
  await sheet.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(wifi('ppsk_net2_2')).toMatchObject({ '.type': 'wifi-station', vid: '2' });
  });
  expect(wifi('ppsk_net1_2')).toMatchObject({ key: 'camera password' });
});

test('with hardware offloading on, none can be added', async () => {
  router.configs.get('milkflint')?.set('wifi', { '.type': 'wifi', '.name': 'wifi', '.anonymous': false, '.index': 5, wed: '1' });
  router.staged = clone(router.configs);
  const screen = await card();
  await screen.getByRole('button', { name: 'Set up Home' }).click();
  const sheet = page.getByRole('dialog');
  await expect.element(sheet.getByText('Hardware offloading (WED)', { exact: false })).toBeVisible();
  expect(sheet.getByRole('button', { name: 'Add a password' }).query()).toBeNull();
});

test('the sheet fits a phone', async () => {
  await page.viewport(375, 800);
  const screen = await card();
  await screen.getByRole('button', { name: 'Set up Home' }).click();
  await page.getByRole('button', { name: 'Add a password' }).click();
  expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(375);
});

test('a device on an extra password is one of the access point’s, with its subnet', async () => {
  const [ap] = await getAccessPoints();
  expect(ap?.netdevs).toEqual(['phy0-ap0', 'phy0-ap0-net1']);
  expect(ap?.stations.map((s) => [s.mac, s.network])).toEqual([
    ['AA:BB:CC:00:00:01', undefined],
    ['AA:BB:CC:00:00:02', 'net1'],
  ]);
});

test('one station reported by the AP and its VLAN appears only on the password’s subnet', async () => {
  const main = STATIONS['phy0-ap0'] ?? [];
  main.push({ mac: 'aa:bb:cc:00:00:02' });
  try {
    const [ap] = await getAccessPoints();
    expect(ap?.stations.map((s) => [s.mac, s.network])).toEqual([
      ['AA:BB:CC:00:00:01', undefined],
      ['AA:BB:CC:00:00:02', 'net1'],
    ]);
  } finally {
    main.pop();
  }
});
