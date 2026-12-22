// Guest Wi-Fi against a pretend Flint 2: a guest network an earlier version
// made shows in the list, on, and its switch turns it off at once (its access
// points off, the rest kept), and Edit hides its name; with none, Add a guest network opens the same
// sheet Subnets & VLANs has, on the Guests kind, and one save makes it; a
// subnet with Wi-Fi of its own shows under Other networks, with its switch;
// and with no country set, none of it goes on the air.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { GuestWifiPage } from '@/features/wifi-guest/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

interface MockSection {
  '.type': string;
  '.name': string;
  '.anonymous': boolean;
  '.index': number;
  [k: string]: unknown;
}

type Configs = Map<string, Map<string, MockSection>>;

const router = vi.hoisted(() => ({ configs: new Map() as Configs, staged: new Map() as Configs }));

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
          const secs = router.configs.get(str(params, 'config'));
          if (secs === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
          return Promise.resolve(parse({ values: Object.fromEntries(secs) }));
        }
        case 'uci.changes':
          return Promise.resolve(parse({ changes: {} }));
        case 'luci-rpc.getDHCPLeases':
          return Promise.resolve(
            parse({ dhcp_leases: [{ ipaddr: '192.168.1.120', macaddr: 'aa:bb:cc:dd:ee:01', hostname: 'laptop' }] }),
          );
        case 'network.interface.dump':
          return Promise.resolve(parse({ interface: [] }));
        case 'network.device.status':
          return Promise.resolve(parse({ lan1: { carrier: true, speed: '1000F' }, lan2: { carrier: false } }));
        case 'luci.getBuiltinEthernetPorts':
          return Promise.resolve(
            parse({
              result: [
                ...['lan1', 'lan2', 'lan3', 'lan4', 'lan5'].map((device) => ({ role: 'lan', device })),
                { role: 'wan', device: 'eth1' },
              ],
            }),
          );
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
  router.configs = new Map([
    [
      'network',
      sections([
        ['device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'] }],
        ['interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'] }],
        ['interface', 'wan', { device: 'eth1', proto: 'dhcp' }],
      ]),
    ],
    [
      'wireless',
      sections([
        ['wifi-device', 'radio0', { band: '2g', country: 'DE' }],
        ['wifi-device', 'radio1', { band: '5g', country: 'DE' }],
        ['wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home' }],
        ['wifi-iface', 'default_radio1', { device: 'radio1', mode: 'ap', network: ['lan'], ssid: 'Home' }],
      ]),
    ],
    ['dhcp', sections([['dhcp', 'lan', { interface: 'lan', start: '100', limit: '150', leasetime: '12h' }]])],
    [
      'firewall',
      sections([
        ['defaults', 'cfg01e63d', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }],
        ['zone', 'cfg02dc81', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }],
        ['zone', 'cfg03dc81', { name: 'wan', network: ['wan'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }],
        ['forwarding', 'cfg04ad58', { src: 'lan', dest: 'wan' }],
      ]),
    ],
    ['milkflint', new Map<string, MockSection>()],
  ]);
  router.staged = clone(router.configs);
});

afterEach(async () => {
  await cleanup();
});

async function openPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <GuestWifiPage />
    </TooltipProvider>,
    { path: '/wifi-guest' },
  );
}

const cfg = (config: string, name: string): MockSection | undefined => router.configs.get(config)?.get(name);

function addGuest(): void {
  const add = (config: string, name: string, type: string, values: Record<string, unknown>): void => {
    const secs = router.configs.get(config);
    secs?.set(name, { '.type': type, '.name': name, '.anonymous': false, '.index': secs.size, ...values });
  };
  add('network', 'guest_dev', 'device', { name: 'br-guest', type: 'bridge', bridge_empty: '1' });
  add('network', 'guest', 'interface', { device: 'br-guest', proto: 'static', ipaddr: ['192.168.9.1/24'] });
  for (const r of ['radio0', 'radio1'])
    add('wireless', `guest_${r}`, 'wifi-iface', {
      device: r,
      mode: 'ap',
      network: 'guest',
      ssid: 'Home-Guest',
      encryption: 'sae-mixed',
      key: 'abcd-efgh-jkmn',
      isolate: '1',
      disabled: '0',
    });
  add('dhcp', 'guest', 'dhcp', { interface: 'guest', start: '100', limit: '150', leasetime: '1h' });
  add('firewall', 'guest', 'zone', { name: 'guest', network: ['guest'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' });
  add('firewall', 'guest_wan', 'forwarding', { src: 'guest', dest: 'wan' });
  router.staged = clone(router.configs);
}

test('a guest network an earlier version made: listed on, and its switch turns it off at once', async () => {
  addGuest();
  const screen = await openPage();
  await expect.element(screen.getByText('Home-Guest on 2.4 GHz and 5 GHz')).toBeVisible();
  await screen.getByRole('switch', { name: 'Guests on' }).click();
  await vi.waitFor(() => {
    expect(cfg('wireless', 'guest_radio0')?.['disabled']).toBe('1');
  });
  expect(cfg('wireless', 'guest_radio1')?.['disabled']).toBe('1');
  expect(cfg('wireless', 'guest_radio1')?.['ssid']).toBe('Home-Guest');
  expect(cfg('network', 'guest')?.['ipaddr']).toEqual(['192.168.9.1/24']);
});

test('Hide the Wi-Fi name: set from Edit on each band, and the list says so', async () => {
  addGuest();
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Edit Guests' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Guests' });
  const hide = sheet.getByRole('switch', { name: 'Hide the Wi-Fi name' });
  await expect.element(hide).not.toBeChecked();
  await hide.click();
  await sheet.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(cfg('wireless', 'guest_radio0')?.['hidden']).toBe('1');
  });
  expect(cfg('wireless', 'guest_radio1')?.['hidden']).toBe('1');
  await expect.element(screen.getByText('Name hidden')).toBeVisible();
});

test('none yet: Add a guest network opens the subnet sheet on Guests, and one save makes it', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('No guest network yet')).toBeVisible();
  await screen.getByRole('button', { name: 'Add a guest network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a guest network' });
  await expect.element(sheet.getByRole('radio', { name: 'Guests' })).toBeChecked();
  await sheet.getByRole('button', { name: 'Add guest network', exact: true }).click();
  await vi.waitFor(() => {
    expect(cfg('network', 'guest')?.['ipaddr']).toEqual(['192.168.9.1/24']);
  });
  expect(cfg('wireless', 'guest_radio0')?.['encryption']).toBe('sae-mixed');
  expect(cfg('firewall', 'guest')?.['input']).toBe('REJECT');
  expect(cfg('milkflint', 'guest')?.['.type']).toBe('guest_network');
  await expect.element(screen.getByText('Your guest network')).toBeVisible();
});

test('no country set yet: a guest network’s Wi-Fi waits for one, and says where; without Wi-Fi it can be added', async () => {
  for (const r of ['radio0', 'radio1']) delete router.configs.get('wireless')?.get(r)?.['country'];
  router.staged = clone(router.configs);
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a guest network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a guest network' });
  await expect.element(sheet.getByText(/Choose the country the router is in first.*It’s on Networks & radios/)).toBeVisible();
  await expect
    .element(sheet.getByRole('link', { name: 'Networks & radios' }))
    .toHaveAttribute('href', expect.stringMatching(/#\/wifi$/));
  const save = sheet.getByRole('button', { name: 'Add guest network', exact: true });
  await expect.element(save).toBeDisabled();
  await sheet.getByRole('switch', { name: 'Its own Wi-Fi' }).click();
  await save.click();
  await vi.waitFor(() => {
    expect(cfg('network', 'guest')?.['ipaddr']).toEqual(['192.168.9.1/24']);
  });
  expect(cfg('wireless', 'guest_radio0')).toBeUndefined();
});

test('a subnet with Wi-Fi of its own: under Other networks, with its own switch', async () => {
  const add = (config: string, name: string, type: string, values: Record<string, unknown>): void => {
    const secs = router.configs.get(config);
    secs?.set(name, { '.type': type, '.name': name, '.anonymous': false, '.index': secs.size, ...values });
  };
  add('network', 'net1_dev', 'device', { name: 'br-net1', type: 'bridge', bridge_empty: '1' });
  add('network', 'net1', 'interface', { device: 'br-net1', proto: 'static', ipaddr: ['192.168.30.1/24'] });
  add('wireless', 'net1_radio0', 'wifi-iface', {
    device: 'radio0',
    mode: 'ap',
    network: ['net1'],
    ssid: 'Home-Cameras',
    encryption: 'sae-mixed',
    key: 'abcd-efgh-jkmn',
    disabled: '0',
  });
  add('dhcp', 'net1', 'dhcp', { interface: 'net1', start: '100', limit: '150', leasetime: '12h' });
  add('firewall', 'net1', 'zone', { name: 'net1', network: ['net1'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' });
  add('firewall', 'net1_wan', 'forwarding', { src: 'net1', dest: 'wan' });
  add('milkflint', 'net1', 'vlan_network', { label: 'Cameras', kind: 'cameras', vid: '30' });
  router.staged = clone(router.configs);
  const screen = await openPage();
  // no guest network: still the way to add one, with the camera Wi-Fi below
  await expect.element(screen.getByText('No guest network yet')).toBeVisible();
  await expect.element(screen.getByText('Other networks')).toBeVisible();
  await expect.element(screen.getByText(/^Subnets with Wi-Fi of their own, from/)).toBeVisible();
  await expect.element(screen.getByText('Home-Cameras on 2.4 GHz')).toBeVisible();
  await screen.getByRole('switch', { name: 'Cameras on' }).click();
  await vi.waitFor(() => {
    expect(cfg('wireless', 'net1_radio0')?.['disabled']).toBe('1');
  });
  // off, it stays listed, to turn back on
  await expect.element(screen.getByRole('switch', { name: 'Cameras on' })).not.toBeChecked();
  expect(cfg('milkflint', 'net1')?.['kind']).toBe('cameras');
});
