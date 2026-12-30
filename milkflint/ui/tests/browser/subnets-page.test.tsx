// Subnets & VLANs against a pretend Flint 2 (five LAN ports on br-lan, WAN
// on eth1). Subnets tab: the main network on VLAN 1 (fixed) with every port
// and its devices counted; a cameras subnet added on LAN 3 from the port
// picker says what saving does and writes the network, its VLAN and the LAN's
// move onto br-lan.1 in one save; a VLAN ID another VLAN has can't be saved;
// a subnet with Wi-Fi removed takes all of it; a guest network shows up by
// itself and goes on a port from its box; the main network's DHCP is changed
// in its sheet. VLANs tab: a port made a trunk carries the main network
// untagged and the subnet tagged, in the table and on the map.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { type Locator, page } from 'vitest/browser';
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

/** A subnet's box on the Subnets tab, or its line on the map. */
const box = (screen: { getByRole: typeof page.getByRole }, name: string): Locator =>
  screen
    .getByRole('list', { name: 'Subnets' })
    .getByRole('listitem')
    .filter({ has: page.getByRole('button', { name: new RegExp(`${name}$`) }) });

/** One of the router's ports as a box draws it. */
const portIn = (subnet: Locator, label: string): Locator =>
  subnet.getByRole('list', { name: 'Ports' }).getByRole('listitem').filter({ hasText: label });

const net = (name: string): MockSection | undefined => router.configs.get('network')?.get(name);

test('the main network on VLAN 1, fixed, with every port, its Wi-Fi and its devices', async () => {
  const screen = await openPage();
  await expect.element(screen.getByText('1 subnet · no VLAN filtering')).toBeVisible();
  const main = box(screen, 'Main network');
  await expect.element(main.getByText('192.168.1.1')).toBeVisible();
  await expect.element(main.getByText('255.255.255.0')).toBeVisible();
  await expect.element(main.getByText('Home')).toBeVisible();
  for (const n of [1, 2, 3, 4, 5]) await expect.element(portIn(main, `LAN ${String(n)}`)).toMatchTextContent(/Untagged$/);
  await expect.element(main.getByLabelText('fixed')).toBeInTheDocument();
  // the laptop's lease is on it
  await expect.element(main.getByText('1', { exact: true })).toBeVisible();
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
  const cameras = box(screen, 'Cameras');
  await expect.element(portIn(cameras, 'LAN 3')).toMatchTextContent(/Untagged$/);
  await expect.element(portIn(cameras, 'LAN 1')).toMatchTextContent(/Not a member$/);
  await expect.element(cameras.getByText('No internet · your devices reach it')).toBeVisible();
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
  await expect.element(box(screen, 'Cameras')).toBeVisible();

  await screen.getByRole('tab', { name: 'VLANs' }).click();
  await screen.getByRole('button', { name: /^LAN 5/ }).click();
  await screen.getByRole('radio', { name: 'Several networks' }).click();
  await screen.getByRole('button', { name: 'Cameras · VLAN 30' }).click();
  await screen.getByRole('button', { name: 'Save', exact: true }).click();

  await vi.waitFor(() => {
    expect(net('vlan30')?.['ports']).toEqual(['lan5:t']);
  });
  expect(net('vlan1')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:u*', 'lan5:u*']);
  // the table: LAN 5 untagged on VLAN 1 and tagged on 30, its untagged frames joining VLAN 1
  const vlans = screen.getByRole('table', { name: 'VLANs' });
  const cell = (row: string, port: number): Locator =>
    vlans
      .getByRole('row')
      .filter({ hasText: row })
      .getByRole('cell')
      .nth(port - 1);
  await expect.element(cell('Cameras', 5)).toMatchTextContent(/Tagged$/);
  await expect.element(cell('Cameras', 4)).toMatchTextContent(/Not a member$/);
  await expect.element(cell('Main network', 5)).toMatchTextContent(/Untagged, primary$/);
  await expect.element(cell('PVID', 5)).toHaveTextContent('1');

  // the map: the port hangs from both lines, and opens its sheet from either
  await screen.getByRole('tab', { name: 'Map' }).click();
  const line = box(screen, 'Cameras');
  await expect.element(line.getByText('192.168.30.0/24')).toBeVisible();
  await expect.element(line.getByText(/192\.168\.30\.1$/)).toBeVisible();
  await expect.element(box(screen, 'Main network').getByRole('button', { name: /^LAN 5/ })).toMatchTextContent(/Untagged$/);
  await line.getByRole('button', { name: /^LAN 5/ }).click();
  await expect.element(screen.getByRole('dialog', { name: 'LAN 5' })).toBeVisible();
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

  await screen.getByRole('button', { name: 'Edit Smart home' }).click();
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
  await screen.getByRole('button', { name: 'Edit Guests' }).click();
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
  await expect.element(portIn(box(screen, 'Guests'), 'LAN 2')).toMatchTextContent(/Untagged$/);

  await screen.getByRole('button', { name: 'Edit Guests' }).click();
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
  await screen.getByRole('button', { name: 'Edit Main network' }).click();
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

test('an editor with edits stays open when the page beside it is pressed; without any it closes', async () => {
  // wide enough to have a page beside it
  await page.viewport(1200, 800);
  const screen = await openPage();
  const editor = screen.getByRole('dialog', { name: 'Main network' });
  const beside = async (): Promise<void> => {
    const scrim = document.elementFromPoint(4, 4);
    if (scrim === null) throw new Error('nothing at the corner of the page');
    await page.elementLocator(scrim).click({ position: { x: 4, y: 4 } });
  };
  await screen.getByRole('button', { name: 'Edit Main network' }).click();
  await expect.element(editor).toBeVisible();
  // it opens on itself, not on a port one key press would change
  await expect.element(editor).toHaveFocus();
  await beside();
  await expect.element(editor).not.toBeInTheDocument();

  await screen.getByRole('button', { name: 'Edit Main network' }).click();
  await editor.getByLabelText('Router address').fill('192.168.9.1');
  await beside();
  await expect.element(editor.getByLabelText('Router address')).toHaveValue('192.168.9.1');
  await editor.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(editor).not.toBeInTheDocument();
});

test('the main network’s sheet saves its DHCP range and a port in one go', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Edit Main network' }).click();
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
  router.configs.get('firewall')?.set('printer', {
    '.type': 'redirect',
    '.name': 'printer',
    '.index': 4,
    '.anonymous': false,
    src: 'wan',
    dest: 'lan',
    target: 'DNAT',
    dest_ip: '192.168.1.30',
  });
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Edit Main network' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Main network' });
  await sheet.getByLabelText('Router address').fill('192.168.1.9');
  await expect.element(sheet.getByText(/Port forwards and static routes/)).not.toBeInTheDocument();
  await sheet.getByLabelText('Router address').fill('192.168.9.1');
  await expect.element(sheet.getByText('This moves the router')).toBeVisible();
  await expect.element(sheet.getByText(/Port forwards and static routes/)).toBeVisible();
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
    .element(sheet.getByText('Casting and AirPlay won’t find its devices unless you turn on discovery below.'))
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

const FIND = 'Let the main network find speakers, TVs and printers here (mDNS)';
const sectionOf = (config: string, name: string): MockSection | undefined => router.configs.get(config)?.get(name);

test('discovery: a subnet paired in its sheet, listed on the tab and the map, switched off and unpaired', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a subnet' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a subnet' });
  await sheet.getByRole('switch', { name: FIND }).click();
  // Smart home is reached by your devices, so nothing warns, and casting isn't said not to work
  await expect.element(sheet.getByText('Your main network can find its devices and connect to them.')).toBeVisible();
  await expect.element(sheet.getByText(/Casting and AirPlay won’t find/)).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();

  await vi.waitFor(() => {
    expect(sectionOf('milkflint', 'mdns_net1')?.['network']).toEqual(['lan', 'net1']);
  });
  expect(sectionOf('milkflint', 'mdns')?.['enabled']).toBe('1');
  expect(sectionOf('firewall', 'net1_mdns')?.['dest_port']).toBe('5353');

  const card = screen.getByRole('region', { name: 'Discovery between subnets' });
  await expect.element(card.getByText('Main network ↔ Smart home')).toBeVisible();
  await expect.element(card.getByText('Smart home and media')).toBeVisible();
  await expect.element(card.getByText(/SSDP or UPnP aren’t covered/)).toBeVisible();

  await card.getByRole('switch', { name: 'Discovery between subnets' }).click();
  await vi.waitFor(() => {
    expect(sectionOf('milkflint', 'mdns')?.['enabled']).toBe('0');
  });
  await expect.element(card.getByText('Off for every pair.')).toBeVisible();

  await card.getByRole('button', { name: 'Edit Main network ↔ Smart home' }).click();
  const edit = screen.getByRole('dialog', { name: 'Smart home' });
  await expect.element(edit.getByText(/Paused: discovery is off for every pair/)).toBeVisible();
  await edit.getByRole('switch', { name: FIND }).click();
  await edit.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(sectionOf('milkflint', 'mdns_net1')).toBeUndefined();
  });
  expect(sectionOf('firewall', 'net1_mdns')).toBeUndefined();
  await expect.element(card.getByText('No pairs yet. Turn it on in a subnet’s settings.')).toBeVisible();
});

test('discovery: a subnet your devices can’t reach warns; a custom list is checked before saving', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Add a subnet' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a subnet' });
  await sheet.getByRole('radio', { name: 'Work or study' }).click();
  await sheet.getByRole('switch', { name: FIND }).click();
  await expect.element(sheet.getByText('Found, but not reachable')).toBeVisible();
  await sheet.getByRole('radio', { name: 'Custom' }).click();
  await sheet.getByRole('textbox', { name: 'Service types' }).fill('printers');
  await expect.element(sheet.getByText('printers isn’t a service type, such as _ipp._tcp.').first()).toBeVisible();
  await sheet.getByRole('textbox', { name: 'Service types' }).fill('_ipp._tcp _airplay._tcp');
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
  await vi.waitFor(() => {
    expect(sectionOf('milkflint', 'mdns_net1')?.['service']).toEqual(['_ipp._tcp', '_airplay._tcp']);
  });
  const card = screen.getByRole('region', { name: 'Discovery between subnets' });
  await expect.element(card.getByText(/Your main network isn’t allowed to reach Work/)).toBeVisible();
});

test('an independent LuCI subnet has a read-only sheet and a link to its editor', async () => {
  const extra = sections([
    ['device', 'studio_bridge', { type: 'bridge', name: 'br-studio', ports: ['lan5'] }],
    ['interface', 'studio', { device: 'br-studio', proto: 'static', ipaddr: '192.168.85.1', netmask: '255.255.255.0' }],
  ]);
  for (const [name, value] of extra) router.configs.get('network')?.set(name, value);
  router.staged = clone(router.configs);
  const before = clone(router.configs);
  const screen = await openPage();
  await box(screen, 'studio')
    .getByRole('button', { name: /studio$/ })
    .click();
  const dialog = screen.getByRole('dialog', { name: 'studio' });
  await expect.element(dialog.getByText('br-studio')).toBeVisible();
  await expect.element(dialog.getByText('192.168.85.1')).toBeVisible();
  await expect
    .element(dialog.getByRole('link', { name: 'Open in LuCI' }))
    .toHaveAttribute('href', '/cgi-bin/luci/admin/network/network');
  expect(dialog.getByRole('textbox').elements()).toHaveLength(0);
  expect(dialog.getByRole('button', { name: /save|delete|remove/i }).elements()).toHaveLength(0);
  await dialog.getByRole('button', { name: 'Close' }).first().click();
  expect(router.configs).toEqual(before);
  expect(router.staged).toEqual(before);
});

type Screen = Awaited<ReturnType<typeof openPage>>;

/** The VLAN table's editor, and a cell of it set to one of LuCI's five. */
async function openTable(screen: Screen): Promise<{ sheet: Locator; set: (cell: string, to: string) => Promise<void> }> {
  await screen.getByRole('button', { name: 'Table', exact: true }).click();
  const sheet = screen.getByRole('dialog', { name: 'VLAN table' });
  return {
    sheet,
    set: async (cell, to) => {
      await sheet.getByRole('combobox', { name: new RegExp(`^${cell}: `) }).click();
      await page.getByRole('option', { name: to, exact: true }).click();
    },
  };
}

test('the VLAN table: a VLAN added with its ports, one primary VLAN a port, the router on it, and deleted again', async () => {
  const screen = await openPage('/subnets/vlans');
  const { sheet, set } = await openTable(screen);
  // the main network can't be deleted, and needs the router
  await expect.element(sheet.getByRole('button', { name: 'Delete Main network' })).not.toBeInTheDocument();
  await expect.element(sheet.getByRole('switch', { name: 'Main network: the router is on it' })).not.toBeInTheDocument();
  await sheet.getByRole('button', { name: 'Add a VLAN' }).click();
  await set('VLAN 100 on LAN 4', 'u* Untagged, primary');
  await set('VLAN 100 on LAN 5', 't Tagged');
  // LAN 4's untagged frames go to one VLAN: no longer the main network
  await expect.element(sheet.getByRole('combobox', { name: 'Main network on LAN 4: Untagged', exact: true })).toBeVisible();
  await set('Main network on LAN 4', '- Not a member');
  await sheet.getByRole('switch', { name: 'VLAN 100: the router is on it' }).click();
  // a computer on LAN 4 would lose the page: asked first
  await sheet.getByRole('button', { name: 'Save', exact: true }).click();
  await screen.getByRole('dialog', { name: 'You may lose this page' }).getByRole('button', { name: 'Save anyway' }).click();
  await vi.waitFor(() => {
    expect(net('vlan100')?.['ports']).toEqual(['lan4:u*', 'lan5:t']);
  });
  expect(net('vlan100')?.['local']).not.toBe('0');
  expect(net('vlan1')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan5:u*']);

  const again = await openTable(screen);
  // a VLAN ID twice can't be saved
  await again.sheet.getByRole('textbox', { name: 'VLAN 100: VLAN ID' }).fill('1');
  await expect.element(again.sheet.getByRole('button', { name: 'Save', exact: true })).toBeDisabled();
  await again.sheet.getByRole('button', { name: /^Delete VLAN/ }).click();
  await again.set('Main network on LAN 4', 'u* Untagged, primary');
  await again.sheet.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('vlan100')).toBeUndefined();
  });
  // one network on every port again: no filtering
  expect(net('vlan1')).toBeUndefined();
  expect(net('cfg030f15')?.['vlan_filtering']).toBeUndefined();
});

test('the VLAN table leaves alone a port another bridge has', async () => {
  const network = router.configs.get('network');
  const bridge = network?.get('cfg030f15');
  if (bridge !== undefined) bridge['ports'] = ['lan1', 'lan2', 'lan3', 'lan4'];
  for (const [name, value] of sections([
    ['device', 'studio_bridge', { type: 'bridge', name: 'br-studio', ports: ['lan5'] }],
    ['interface', 'studio', { device: 'br-studio', proto: 'static', ipaddr: '192.168.85.1', netmask: '255.255.255.0' }],
  ]))
    network?.set(name, value);
  router.staged = clone(router.configs);
  const screen = await openPage('/subnets/vlans');
  const { sheet } = await openTable(screen);
  const cell = sheet.getByRole('combobox', { name: 'Main network on LAN 5: Not a member' });
  await expect.element(cell).toBeDisabled();
  await expect.element(cell).toHaveAttribute('title', expect.stringMatching(/^Used by .*studio.*: change it in LuCI$/));
  await expect.element(sheet.getByRole('combobox', { name: 'Main network on LAN 4: Untagged, primary' })).toBeEnabled();
});

/** The router's bridge VLAN with this ID, whatever its section is called. */
const vlan = (vid: string): MockSection | undefined =>
  [...(router.configs.get('network')?.values() ?? [])].find((s) => s['.type'] === 'bridge-vlan' && s['vlan'] === vid);

/** A VLAN's own editor, from its row on the VLANs tab. */
async function openVlan(screen: Screen, row: RegExp, title: string): Promise<Locator> {
  await screen.getByRole('table', { name: 'VLANs' }).getByRole('button', { name: row }).click();
  return screen.getByRole('dialog', { name: title });
}

test('VLANs renumbered on their tab: the main network’s and a subnet’s, which then leaves its ports as it was saved', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Cameras' }).click();
  await screen
    .getByRole('group', { name: 'Ports for Cameras' })
    .getByRole('button', { name: /^LAN 3/ })
    .click();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('vlan30')?.['ports']).toEqual(['lan3:u*']);
  });
  await screen.getByRole('tab', { name: 'VLANs' }).click();

  const main = await openVlan(screen, /^VLAN 1 ?Main network/, 'Main network');
  // it can't be taken off its ports in one go
  await expect.element(main.getByRole('button', { name: 'Take it off every port' })).not.toBeInTheDocument();
  await main.getByLabelText('VLAN ID').fill('2');
  await expect.element(main.getByText('The main network moves to VLAN 2')).toBeVisible();
  await main.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('lan')?.['device']).toBe('br-lan.2');
  });
  expect(vlan('1')).toBeUndefined();
  expect(vlan('2')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan4:u*', 'lan5:u*']);

  const cameras = await openVlan(screen, /^VLAN 30 ?Cameras/, 'Cameras');
  await cameras.getByLabelText('VLAN ID').fill('35');
  await cameras.getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('net1_dev')?.['ports']).toEqual(['br-lan.35']);
  });
  expect(vlan('30')).toBeUndefined();
  expect(vlan('35')?.['ports']).toEqual(['lan3:u*']);

  // an ID half typed doesn't keep it on its ports, or get saved
  const off = await openVlan(screen, /^VLAN 35 ?Cameras/, 'Cameras');
  await off.getByLabelText('VLAN ID').fill('2');
  await expect.element(off.getByRole('button', { name: 'Save', exact: true })).toBeDisabled();
  await off.getByRole('button', { name: 'Take it off every port' }).click();
  await vi.waitFor(() => {
    expect(net('net1_dev')?.['ports']).toBeUndefined();
  });
  expect(vlan('35')).toBeUndefined();
  // LAN 3 is back on the main network
  expect(vlan('2')?.['ports']).toEqual(['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:u*', 'lan5:u*']);
  expect(net('net1')?.['ipaddr']).toEqual(['192.168.30.1/24']);
  await expect.element(screen.getByRole('button', { name: /^VLAN 35 ?Cameras/ })).toBeVisible();
});

test('a VLAN that only passes between ports is deleted from its editor, whatever was typed there', async () => {
  const screen = await openPage('/subnets/vlans');
  await screen.getByRole('button', { name: 'Add a VLAN' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a VLAN' });
  await sheet.getByLabelText('Name').fill('TV box');
  for (const p of ['LAN 4', 'LAN 5'])
    await sheet
      .getByRole('radiogroup', { name: `${p} on this network` })
      .getByRole('radio', { name: 'Tagged', exact: true })
      .click();
  await sheet.getByRole('button', { name: 'Add VLAN', exact: true }).click();
  await vi.waitFor(() => {
    expect(net('vlan100')?.['ports']).toEqual(['lan4:t', 'lan5:t']);
  });
  const saved = await openVlan(screen, /^VLAN 100 ?TV box/, 'TV box');
  await saved.getByLabelText('VLAN ID').fill('1');
  await saved.getByRole('button', { name: 'Delete this VLAN' }).click();
  await vi.waitFor(() => {
    expect(net('vlan100')).toBeUndefined();
  });
  expect(net('lan')?.['device']).toBe('br-lan');
});

test('a subnet LuCI gave another protocol or zone: what a save would leave alone can’t be changed', async () => {
  const screen = await openPage();
  // the add sheet starts as a smart home
  for (const [open, kind] of [
    ['Cameras', 'Cameras'],
    ['Add a subnet', 'Smart home'],
  ] as const) {
    await screen.getByRole('button', { name: open, exact: true }).click();
    await screen
      .getByRole('group', { name: `Ports for ${kind}` })
      .getByRole('button', { name: kind === 'Cameras' ? /^LAN 3/ : /^LAN 4/ })
      .click();
    await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
    await expect.element(box(screen, kind)).toBeVisible();
  }
  await cleanup();
  // LuCI: cameras' addresses from a DHCP server elsewhere, the smart home in a zone under another name
  const cameras = net('net1');
  if (cameras !== undefined) cameras['proto'] = 'dhcp';
  const zone = sectionOf('firewall', 'net2');
  if (zone !== undefined) zone['name'] = 'iot';
  router.staged = clone(router.configs);

  const again = await openPage();
  await again.getByRole('button', { name: 'Edit Cameras' }).click();
  const sheet = again.getByRole('dialog', { name: 'Cameras' });
  // the smart home's zone isn't one these switches can name
  await expect.element(sheet.getByRole('heading', { name: 'What it can reach' })).toBeVisible();
  await expect.element(sheet.getByRole('group', { name: 'Other subnets it can reach' })).not.toBeInTheDocument();
  await sheet.getByRole('button', { name: /^Addresses and DHCP/ }).click();
  await expect.element(sheet.getByLabelText('Router address')).toBeDisabled();
  await expect.element(sheet.getByRole('combobox', { name: 'Size' })).toBeDisabled();
  await sheet.getByLabelText('Name').fill('Doorbells');
  await again.getByRole('dialog', { name: 'Doorbells' }).getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(sectionOf('milkflint', 'net1')?.['label']).toBe('Doorbells');
  });
  expect(net('net1')?.['proto']).toBe('dhcp');
});

test('a subnet with extra Wi-Fi passwords and no Wi-Fi of its own: whether its devices are kept apart is still a choice', async () => {
  const screen = await openPage();
  await screen.getByRole('button', { name: 'Cameras' }).click();
  await screen
    .getByRole('group', { name: 'Ports for Cameras' })
    .getByRole('button', { name: /^LAN 3/ })
    .click();
  await screen.getByRole('button', { name: 'Add subnet', exact: true }).click();
  await expect.element(box(screen, 'Cameras')).toBeVisible();
  await cleanup();
  const wireless = router.configs.get('wireless');
  for (const ap of wireless?.values() ?? []) if (String(ap['network']) === 'net1') ap['disabled'] = '1';
  const iface = ['default_radio0'];
  for (const [name, value] of sections([
    ['wifi-vlan', 'ppsk_net1_1', { iface, name: 'net1', vid: '1', network: ['net1'] }],
    ['wifi-station', 'ppsk_net1_2', { iface, vid: '1', key: 'camera password' }],
  ]))
    wireless?.set(name, value);
  router.staged = clone(router.configs);

  const again = await openPage();
  const apart = page.getByRole('switch', { name: 'Keep Wi-Fi devices apart' });
  await again.getByRole('button', { name: 'Edit Cameras' }).click();
  await expect.element(apart).not.toBeChecked();
  await apart.click();
  await page.getByRole('dialog', { name: 'Cameras' }).getByRole('button', { name: 'Save', exact: true }).click();
  await vi.waitFor(() => {
    expect(sectionOf('wireless', 'ppsk_net1_1')?.['bridge_isolate']).toBe('1');
  });
  // and it's shown as saved
  await again.getByRole('button', { name: 'Edit Cameras' }).click();
  await expect.element(apart).toBeChecked();
});
