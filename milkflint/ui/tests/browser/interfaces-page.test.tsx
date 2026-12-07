// The Interfaces & devices page in a real browser, against a pretend router:
// each interface with its state and the page that keeps it, a restart as
// ifup does it, a stop only after a confirm, and a port's MAC address saved
// in a device section of its own, as LuCI adds one.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { InterfacesPage } from '@/features/interfaces/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ runs: [] as string[], writes: [] as string[] }));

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
      lan1: { devtype: 'dsa', up: true, carrier: true, speed: '1000F', macaddr: '02:00:00:00:00:01', mtu: 1500 },
      lan2: { devtype: 'dsa', up: true, carrier: false, macaddr: '02:00:00:00:00:01', mtu: 1500 },
      eth1: { devtype: 'ethernet', up: true, carrier: true, speed: '2500F', macaddr: '02:00:00:00:00:02', mtu: 1500 },
    },
  };
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object} ${method}${object === 'uci' && method === 'get' ? ` ${String(params['config'])}` : ''}`;
      if (!(key in answers)) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
      return Promise.resolve(schema.parse(answers[key]));
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      if (object === 'network.interface') router.runs.push(`${method} ${String(params['interface'])}`);
      if (object === 'uci' && method !== 'revert') router.writes.push(`${method} ${JSON.stringify(params)}`);
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.runs = [];
  router.writes = [];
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
