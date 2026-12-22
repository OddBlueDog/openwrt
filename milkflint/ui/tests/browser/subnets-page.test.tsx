// Subnets & VLANs against a pretend Flint 2 (five LAN ports on br-lan, WAN
// on eth1). Subnets tab: the main network on VLAN 1 (fixed) with every port
// and its devices counted; a cameras subnet added on LAN 3 from the port
// picker says what saving does and writes the network, its VLAN and the LAN's
// move onto br-lan.1 in one save; a VLAN ID another VLAN has can't be saved;
// a subnet with Wi-Fi removed takes all of it; a guest network shows up by
// itself and goes on a port from its row; the main network's DHCP is changed
// in its sheet. VLANs tab: a port made a trunk carries the main network
// untagged and the subnet tagged.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { SubnetsPage } from '@/features/vlans/page';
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

async function openPage(path = '/subnets'): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  return renderWithProviders(
    <TooltipProvider>
      <SubnetsPage />
    </TooltipProvider>,
    { path },
  );
}

const net = (name: string): MockSection | undefined => router.configs.get('network')?.get(name);

test('the main network on VLAN 1, fixed, with every port, its Wi-Fi and its devices', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('1 subnet · no VLAN filtering')).toBeVisible();
  const table = screen.getByRole('table', { name: 'Subnets' });
  const main = table.getByRole('row').filter({ hasText: 'Main network' });
  await expect.element(main.getByText('192.168.1.1/24')).toBeVisible();
  await expect.element(main.getByText('Home')).toBeVisible();
  await expect.element(main.getByText('LAN 1–5')).toBeVisible();
  await expect.element(main.getByLabelText('fixed')).toBeInTheDocument();
  // the laptop's lease is on it
  await expect.element(main.getByRole('cell', { name: '1', exact: true })).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Smart home' })).toBeVisible();
});

test('a cameras subnet on LAN 3: one save writes the network, its VLAN and the LAN’s move to br-lan.1', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Cameras' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'Add a subnet' })).toBeVisible();
  await expect.element(screen.getByText('Nothing leads to it yet')).toBeVisible();
  await screen
    .getByRole('group', { name: 'Ports for Cameras' })
    .getByRole('button', { name: /^LAN 3/ })
    .click();
  await expect.element(screen.getByText(/Your main network moves onto VLAN 1 \(br-lan\.1\)/)).toBeVisible();
  await expect
    .element(screen.getByText('LAN 3 leaves the main network: a computer plugged in there loses this page.'))
    .toBeVisible();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();

  await vi.waitFor(() => {
    expect(net('lan')?.['device']).toBe('br-lan.1');
  });
  expect(net('cfg030f15')?.['vlan_filtering']).toBe('1');
  expect(net('vlan1')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan4:u*', 'lan5:u*']);
  expect(net('vlan30')?.['ports']).toEqual(['lan3:u*']);
  expect(net('net1_dev')?.['ports']).toEqual(['br-lan.30']);
  expect(net('net1')?.['ipaddr']).toEqual(['192.168.30.1/24']);
  expect(router.configs.get('firewall')?.get('net1')?.['input']).toBe('REJECT');
  expect(router.configs.get('firewall')?.get('lan_net1')?.['dest']).toBe('net1');
  expect(router.configs.get('milkflint')?.get('net1')?.['label']).toBe('Cameras');
  const row = screen.getByRole('table', { name: 'Subnets' }).getByRole('row').filter({ hasText: 'Cameras' });
  await expect.element(row.getByText('LAN 3')).toBeVisible();
  await expect.element(row.getByText('No internet · your devices reach it')).toBeVisible();
  await expect.element(screen.getByText('2 subnets · VLAN filtering on br-lan')).toBeVisible();
});

test('a VLAN ID another VLAN has can’t be saved', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a subnet' }).click();
  await screen.getByRole('button', { name: /^Through a switch or access point/ }).click();
  await screen.getByLabelText('VLAN ID').fill('1');
  await expect.element(screen.getByText('VLAN 1 is taken: pick another.').first()).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Add subnet', exact: true })).toBeDisabled();
});

test('a trunk on the VLANs tab: the main network untagged, the cameras subnet tagged', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Cameras' }).click();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
  await expect.element(screen.getByRole('table', { name: 'Subnets' }).getByText('Cameras')).toBeVisible();

  await screen.getByRole('tab', { name: 'VLANs' }).click();
  await screen.getByRole('button', { name: /^LAN 5/ }).click();
  await screen.getByRole('radio', { name: 'Several networks' }).click();
  await screen.getByRole('button', { name: 'Cameras · VLAN 30' }).click();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();

  await vi.waitFor(() => {
    expect(net('vlan30')?.['ports']).toEqual(['lan5:t']);
  });
  expect(net('vlan1')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:u*', 'lan5:u*']);
  await expect.element(screen.getByText('Trunk: Main network + 1 tagged')).toBeVisible();
  const vlans = screen.getByRole('table', { name: 'VLANs' });
  await expect.element(vlans.getByRole('row').filter({ hasText: 'Cameras' }).getByText('LAN 5')).toBeVisible();
});

test('removing a subnet with Wi-Fi takes all of it, and the main network goes back to plain br-lan', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a subnet' }).click();
  await screen
    .getByRole('group', { name: 'Ports for Smart home' })
    .getByRole('button', { name: /^LAN 4/ })
    .click();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
  await vi.waitFor(() => {
    expect(router.configs.get('wireless')?.get('net1_radio0')?.['network']).toEqual(['net1']);
  });

  await screen.getByRole('button', { name: 'Open Smart home' }).click();
  await screen.getByRole('button', { name: 'Remove', exact: true }).click();
  // the dialog says what removing it does to devices, as a save would
  const dialog = screen.getByRole('dialog', { name: 'Remove Smart home?' });
  await expect.element(dialog.getByText('When it’s removed')).toBeVisible();
  await expect.element(dialog.getByText(/Smart home goes, with its addresses, Wi-Fi and firewall zone/)).toBeVisible();
  await expect.element(dialog.getByText(/the ports go back to one plain network/)).toBeVisible();
  await dialog.getByRole('button', { name: 'Remove', exact: true }).click();

  await vi.waitFor(() => {
    expect(net('lan')?.['device']).toBe('br-lan');
  });
  for (const cfg of ['network', 'wireless', 'dhcp', 'firewall', 'milkflint'])
    expect(
      [...(router.configs.get(cfg)?.keys() ?? [])].filter((k) => k.includes('net1')),
      cfg,
    ).toEqual([]);
  expect(net('cfg030f15')?.['vlan_filtering']).toBeUndefined();
  expect(net('vlan1')).toBeUndefined();
  await expect.element(screen.getByText('1 subnet · no VLAN filtering')).toBeVisible();
});

test('a guest network shows up by itself, opens the same sheet as any subnet, and goes on a port and off it again', async () => {
  const network = router.configs.get('network');
  network?.set('guest_dev', {
    '.type': 'device',
    '.name': 'guest_dev',
    '.anonymous': false,
    '.index': 9,
    name: 'br-guest',
    type: 'bridge',
    bridge_empty: '1',
  });
  network?.set('guest', {
    '.type': 'interface',
    '.name': 'guest',
    '.anonymous': false,
    '.index': 10,
    device: 'br-guest',
    proto: 'static',
    ipaddr: ['192.168.9.1/24'],
  });
  router.staged = clone(router.configs);
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Open Guests' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'Guests' })).toBeVisible();
  await screen
    .getByRole('group', { name: 'Ports for Guests' })
    .getByRole('button', { name: /^LAN 2/ })
    .click();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('guest_dev')?.['ports']).toEqual(['br-lan.9']);
  });
  expect(net('vlan9')?.['ports']).toEqual(['lan2:u*']);
  const row = screen.getByRole('table', { name: 'Subnets' }).getByRole('row').filter({ hasText: 'Guests' });
  await expect.element(row.getByText('LAN 2')).toBeVisible();

  await screen.getByRole('button', { name: 'Open Guests' }).click();
  // the same sheet as any subnet: every setting, and the note that it's a guest network
  await expect.element(screen.getByText('A guest network')).toBeVisible();
  await expect.element(screen.getByRole('heading', { name: 'What it can reach' })).toBeVisible();
  await screen
    .getByRole('group', { name: 'Ports for Guests' })
    .getByRole('button', { name: /^LAN 2/ })
    .click();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('guest_dev')?.['ports']).toBeUndefined();
  });
  expect(net('vlan9')).toBeUndefined();
  expect(net('lan')?.['device']).toBe('br-lan');
  expect(net('guest')?.['device']).toBe('br-guest');
});

test('the main network’s sheet: its VLAN ID can’t be changed there; its DHCP saves as LAN & DHCP does', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Open Main network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Main network' });
  await expect.element(sheet.getByText('Changed only on the VLANs tab')).toBeVisible();
  await expect.element(sheet.getByRole('textbox', { name: 'VLAN ID' })).not.toBeInTheDocument();
  await sheet.getByRole('switch', { name: 'Hand out addresses' }).click();
  await sheet.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(router.configs.get('dhcp')?.get('lan')?.['ignore']).toBe('1');
  });
  expect(net('lan')?.['ipaddr']).toEqual(['192.168.1.1/24']);
});

test('the main network’s sheet saves its DHCP range and a port in one go', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Open Main network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Main network' });
  await sheet.getByRole('button', { name: /^Addresses it hands out/ }).click();
  await sheet.getByLabelText('How many').fill('140');
  await sheet
    .getByRole('group', { name: 'Ports for the main network' })
    .getByRole('button', { name: /^LAN 2/ })
    .click();
  await sheet.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(router.configs.get('dhcp')?.get('lan')?.['limit']).toBe('140');
  });
  expect(net('cfg030f15')?.['ports']).toEqual(['lan1', 'lan3', 'lan4', 'lan5']);
  expect(net('lan')?.['ipaddr']).toEqual(['192.168.1.1/24']);
});

test('a new router address asks first, and Cancel writes nothing', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Open Main network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Main network' });
  await sheet.getByLabelText('Router address').fill('192.168.9.1');
  await expect.element(sheet.getByText('This moves the router')).toBeVisible();
  await sheet.getByRole('button', { name: 'Save and move' }).click();
  const ask = screen.getByRole('dialog', { name: 'Move the router to 192.168.9.1?' });
  await expect.element(ask).toBeVisible();
  await ask.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(ask).not.toBeInTheDocument();
  expect(net('lan')?.['ipaddr']).toEqual(['192.168.1.1/24']);
});

test('reaching your devices from a subnet warns that it no longer protects them; casting is said not to cross', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a subnet' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a subnet' });
  // Smart home: your devices reach it, so casting's limit is said
  await expect
    .element(sheet.getByText('Casting and AirPlay won’t find its devices: keep speakers and TVs on your main network.'))
    .toBeVisible();
  await sheet.getByRole('switch', { name: 'It can reach your devices' }).click();
  await expect.element(sheet.getByText('It’s as open to your devices as your main network')).toBeVisible();
  // Work: kept apart both ways; turning the one way on says what it gives up
  await sheet.getByRole('radio', { name: 'Work or study' }).click();
  await sheet.getByRole('switch', { name: 'It can reach your devices' }).click();
  await expect.element(sheet.getByText('It no longer protects your devices')).toBeVisible();
  await sheet.getByRole('switch', { name: 'It can reach your devices' }).click();
  await expect.element(sheet.getByText('It no longer protects your devices')).not.toBeInTheDocument();
});

test('every port onto a new pass-through VLAN asks first: Cancel writes nothing, Save anyway goes ahead', async () => {
  const screen = await openPage('/subnets/vlans');
  await screen.getByRole('button', { name: 'Add a VLAN' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a VLAN' });
  for (const p of ['LAN 1', 'LAN 2', 'LAN 3', 'LAN 4', 'LAN 5'])
    await sheet
      .getByRole('radiogroup', { name: `${p} on this network` })
      .getByRole('radio', { name: 'Untagged' })
      .click();
  await expect.element(sheet.getByText('You may lose this page')).toBeVisible();
  await sheet.getByRole('button', { name: 'Add VLAN', exact: true }).click();
  const ask = screen.getByRole('dialog', { name: 'You may lose this page' });
  await expect.element(ask.getByText(/^No Ethernet port is on your main network any more/)).toBeVisible();
  await ask.getByRole('button', { name: 'Cancel' }).click();
  expect(net('vlan100')).toBeUndefined();

  await sheet.getByRole('button', { name: 'Add VLAN', exact: true }).click();
  await screen.getByRole('dialog', { name: 'You may lose this page' }).getByRole('button', { name: 'Save anyway' }).click();
  await vi.waitFor(() => {
    expect(net('vlan100')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:u*', 'lan5:u*']);
  });
});
