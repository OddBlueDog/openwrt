// The Interfaces & devices page in a real browser, against a pretend router:
// each interface with its state and the page that keeps it, a restart as
// ifup does it, a stop only after a confirm, and a port's MAC address and
// speed saved in a device section of its own, as LuCI adds one, and read back.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InterfacesPage } from '@/features/interfaces/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

type Sections = Record<string, Record<string, unknown>>;
/** `added`: the device sections saved here, or there before the page opened */
const router = vi.hoisted((): { runs: string[]; writes: string[]; added: Sections } => ({ runs: [], writes: [], added: {} }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  // a section as `uci get` gives it
  const section = (name: string, type: string, i: number, options: Record<string, string | string[]>): unknown => ({
    '.anonymous': name.startsWith('cfg'),
    '.type': type,
    '.name': name,
    '.index': i,
    ...options,
  });
  const write = (method: string, params: Record<string, unknown>): void => {
    const name = typeof params['section'] === 'string' ? params['section'] : 'cfg09';
    const values = params['values'] as Record<string, string> | undefined;
    if (method === 'add') router.added[name] = section(name, 'device', 9, values ?? {}) as Sections[string];
    else if (method === 'set') Object.assign(router.added[name] ?? {}, values);
    else if (method === 'delete' && Array.isArray(params['options']))
      for (const o of params['options'] as string[]) Reflect.deleteProperty(router.added[name] ?? {}, o);
    else if (method === 'delete') Reflect.deleteProperty(router.added, name);
  };
  const answers: Record<string, unknown> = {
    'uci get network': {
      values: {
        loopback: section('loopback', 'interface', 0, { device: 'lo', proto: 'static' }),
        cfg01: section('cfg01', 'device', 1, { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2'] }),
        lan: section('lan', 'interface', 2, { proto: 'static', device: 'br-lan' }),
        wan: section('wan', 'interface', 3, { proto: 'dhcp', device: 'eth1' }),
        tunnel: section('tunnel', 'interface', 4, { proto: 'gre', peeraddr: '203.0.113.9' }),
      },
    },
    'uci get milkflint': { values: {} },
    'uci changes': { changes: {} },
    'luci getBuiltinEthernetPorts': {
      result: [
        { role: 'lan', device: 'lan1' },
        { role: 'lan', device: 'lan2' },
        { role: 'wan', device: 'eth1' },
      ],
    },
    'network.interface dump': {
      interface: [
        {
          interface: 'lan',
          up: true,
          uptime: 7200,
          proto: 'static',
          l3_device: 'br-lan',
          'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
        },
        { interface: 'wan', up: true, uptime: 60, proto: 'dhcp', l3_device: 'eth1' },
        { interface: 'tunnel', up: false, proto: 'gre' },
      ],
    },
    'network.device status': {
      'br-lan': { devtype: 'bridge', up: true, carrier: true, macaddr: '02:00:00:00:00:01', mtu: 1500 },
      lan1: {
        devtype: 'dsa',
        up: true,
        carrier: true,
        speed: '1000F',
        macaddr: '02:00:00:00:00:01',
        mtu: 1500,
        'link-supported': ['100baseT-H', '100baseT-F', '1000baseT-F', '2500baseT-F'],
        // a device that has no 100 Mbit/s
        'link-partner-advertising': ['1000baseT-F', '10000baseT-F'],
      },
      lan2: { devtype: 'dsa', up: true, carrier: false, macaddr: '02:00:00:00:00:01', mtu: 1500 },
      eth1: { devtype: 'ethernet', up: true, carrier: true, speed: '2500F', macaddr: '02:00:00:00:00:02', mtu: 1500 },
    },
  };
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object} ${method}${object === 'uci' && method === 'get' ? ` ${String(params['config'])}` : ''}`;
      if (!(key in answers)) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
      if (key !== 'uci get network') return Promise.resolve(schema.parse(answers[key]));
      const { values } = answers[key] as { values: Sections };
      return Promise.resolve(schema.parse({ values: { ...values, ...router.added } }));
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      if (object === 'network.interface') router.runs.push(`${method} ${String(params['interface'])}`);
      if (object === 'uci' && method !== 'revert') router.writes.push(`${method} ${JSON.stringify(params)}`);
      if (object === 'uci') write(method, params);
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.runs = [];
  router.writes = [];
  router.added = {};
});

afterEach(async () => {
  await cleanup();
});

async function draw(sub = ''): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = `#/interfaces${sub}`;
  return renderWithProviders(
    <TooltipProvider>
      <InterfacesPage />
    </TooltipProvider>,
  );
}

test('every interface but loopback, with its state and the page it’s set up on', async () => {
  const screen = await draw();
  const table = screen.getByRole('table', { name: 'Interfaces' });
  await expect.element(table.getByText('192.168.1.1/24')).toBeVisible();
  await expect.element(table.getByRole('link', { name: 'LAN & DHCP' })).toBeVisible();
  await expect.element(table.getByRole('link', { name: 'Internet' })).toBeVisible();
  await expect.element(table.getByRole('link', { name: /LuCI/ })).toBeVisible();
  expect(table.getByText('loopback').elements()).toHaveLength(0);
});

test('restart is a stop and a start; a stopped one starts', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Restart wan' }).click();
  await expect.poll(() => router.runs).toEqual(['down wan', 'up wan']);
  await screen.getByRole('button', { name: 'Start tunnel' }).click();
  await expect.poll(() => router.runs).toEqual(['down wan', 'up wan', 'up tunnel']);
});

test('stopping asks first, and says the internet goes with wan', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Stop wan' }).click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText(/no internet while it’s stopped/)).toBeVisible();
  expect(router.runs).toEqual([]);
  await dialog.getByRole('button', { name: 'Stop' }).click();
  await expect.poll(() => router.runs).toEqual(['down wan']);
});

test('a port’s own MAC address: a device section added for it, as LuCI adds one', async () => {
  const screen = await draw('/devices');
  const table = screen.getByRole('table', { name: 'Devices' });
  await expect.element(table.getByText('1 Gbit/s')).toBeVisible();
  await table.getByRole('button', { name: 'Edit lan1' }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'MAC address' }).fill('02:AA:BB:CC:DD:EE');
  await sheet.getByRole('button', { name: 'Save' }).click();
  await expect
    .poll(() => router.writes)
    .toEqual([
      'add {"config":"network","type":"device","values":{"name":"lan1","macaddr":"02:AA:BB:CC:DD:EE"}}',
      'apply {"rollback":false}',
    ]);
});

test('a port’s speed: its slower ones, a warning when the plugged-in device can’t do it, and saved in its section', async () => {
  const screen = await draw('/devices');
  const table = screen.getByRole('table', { name: 'Devices' });
  await table.getByRole('button', { name: 'Edit lan1' }).click();
  const sheet = screen.getByRole('dialog');
  const speed = sheet.getByRole('combobox', { name: 'Port speed' });
  await expect.element(speed).toHaveTextContent('Automatic, up to 2.5 Gbit/s');
  await speed.click();
  await expect
    .poll(() =>
      screen
        .getByRole('option')
        .elements()
        .map((o) => o.textContent),
    )
    .toEqual(['Automatic, up to 2.5 Gbit/s', '1 Gbit/s', '100 Mbit/s']);
  await screen.getByRole('option', { name: '100 Mbit/s' }).click();
  await expect.element(sheet.getByText(/can’t do 100 Mbit\/s, so it would lose its connection/)).toBeVisible();
  await speed.click();
  await screen.getByRole('option', { name: '1 Gbit/s', exact: true }).click();
  await expect.poll(() => sheet.getByText(/would lose its connection/).elements()).toHaveLength(0);
  await sheet.getByRole('button', { name: 'Save' }).click();
  await expect
    .poll(() => router.writes)
    .toEqual(['add {"config":"network","type":"device","values":{"name":"lan1","speed":"1000"}}', 'apply {"rollback":false}']);
});

test('a port’s speed is there when its sheet is opened again, and Automatic takes it out', async () => {
  const screen = await draw('/devices');
  const open = screen.getByRole('table', { name: 'Devices' }).getByRole('button', { name: 'Edit lan1' });
  const sheet = screen.getByRole('dialog');
  const speed = sheet.getByRole('combobox', { name: 'Port speed' });
  await open.click();
  await speed.click();
  await screen.getByRole('option', { name: '1 Gbit/s', exact: true }).click();
  await sheet.getByRole('button', { name: 'Save' }).click();
  await expect.element(sheet).not.toBeInTheDocument();
  expect(router.added['cfg09']).toMatchObject({ name: 'lan1', speed: '1000' });

  await open.click();
  await expect.element(speed).toHaveTextContent('1 Gbit/s');
  router.writes = [];
  await speed.click();
  await screen.getByRole('option', { name: /^Automatic/ }).click();
  await sheet.getByRole('button', { name: 'Save' }).click();
  await expect.element(sheet).not.toBeInTheDocument();
  expect(router.writes).toEqual(['delete {"config":"network","section":"cfg09"}', 'apply {"rollback":false}']);

  await open.click();
  await expect.element(speed).toHaveTextContent('Automatic, up to 2.5 Gbit/s');
});

test.each(['0100', '0', '1000F'])(
  'a speed the port can’t have, set by hand (%s), is shown as it is, and saving the MTU keeps it',
  async (stored) => {
    router.added = {
      cfg09: { '.anonymous': true, '.type': 'device', '.name': 'cfg09', '.index': 9, name: 'lan1', speed: stored },
    };
    const screen = await draw('/devices');
    const open = screen.getByRole('table', { name: 'Devices' }).getByRole('button', { name: 'Edit lan1' });
    const sheet = screen.getByRole('dialog');
    const speed = sheet.getByRole('combobox', { name: 'Port speed' });
    await open.click();
    await expect.element(speed).toHaveTextContent(`${stored} (not a speed of this port)`);
    expect(sheet.getByText(/would lose its connection/).elements()).toHaveLength(0);
    await sheet.getByRole('textbox', { name: 'MTU' }).fill('1492');
    await sheet.getByRole('button', { name: 'Save' }).click();
    await expect.element(sheet).not.toBeInTheDocument();
    expect(router.writes).toEqual([
      'set {"config":"network","section":"cfg09","values":{"mtu":"1492"}}',
      'apply {"rollback":false}',
    ]);
    await open.click();
    await expect.element(speed).toHaveTextContent(`${stored} (not a speed of this port)`);
    // gone once another is picked, with the MTU left
    await speed.click();
    await screen.getByRole('option', { name: /^Automatic/ }).click();
    await sheet.getByRole('button', { name: 'Save' }).click();
    await expect.element(sheet).not.toBeInTheDocument();
    expect(router.added['cfg09']).toMatchObject({ name: 'lan1', mtu: '1492' });
    expect(router.added['cfg09']).not.toHaveProperty('speed');
  },
);

test('a bridge has no speed to set', async () => {
  const screen = await draw('/devices');
  await screen.getByRole('table', { name: 'Devices' }).getByRole('button', { name: 'Edit br-lan' }).click();
  const sheet = screen.getByRole('dialog');
  await expect.element(sheet.getByRole('textbox', { name: 'MTU' })).toBeVisible();
  expect(sheet.getByRole('combobox').elements()).toHaveLength(0);
});
