// The Static routes page in a real browser, against a pretend router: routes
// read as LuCI shows them (an old netmask folded in), a VPN tunnel's route
// left to its page, a new route added as an unnamed section with what was
// typed, and a route turned off with its switch.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { StaticRoutesPage } from '@/features/static-routes/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

const router = vi.hoisted(() => ({ writes: [] as string[] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  // a section as `uci get` gives it
  const section = (name: string, type: string, i: number, options: Record<string, string>): unknown => ({
    '.anonymous': name.startsWith('cfg'),
    '.type': type,
    '.name': name,
    '.index': i,
    ...options,
  });
  const answers: Record<string, unknown> = {
    'uci get network': {
      values: {
        lan: section('lan', 'interface', 0, { proto: 'static', device: 'br-lan' }),
        wan: section('wan', 'interface', 1, { proto: 'dhcp', device: 'eth1' }),
        cfg01: section('cfg01', 'route', 2, {
          interface: 'lan',
          target: '10.98.0.0',
          netmask: '255.255.0.0',
          gateway: '192.168.1.50',
        }),
        wg_out_default: section('wg_out_default', 'route', 3, { interface: 'wg_out', target: '0.0.0.0/0', table: '2100' }),
      },
    },
    'uci get milkflint': { values: {} },
    'uci changes': { changes: {} },
    'luci getBuiltinEthernetPorts': { result: [] },
    'network.interface dump': {
      interface: [
        { interface: 'lan', up: true, proto: 'static' },
        { interface: 'wan', up: false, pending: true, proto: 'dhcp' },
      ],
    },
    'network.device status': {},
  };
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const key = `${object} ${method}${object === 'uci' && method === 'get' ? ` ${String(params['config'])}` : ''}`;
      if (!(key in answers)) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
      return Promise.resolve(schema.parse(answers[key]));
    },
    exec: (object: string, method: string, params: Record<string, unknown> = {}) => {
      if (object === 'uci' && method !== 'revert') router.writes.push(`${method} ${JSON.stringify(params)}`);
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  router.writes = [];
});

afterEach(async () => {
  await cleanup();
});

async function draw(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/static-routes';
  return renderWithProviders(
    <TooltipProvider>
      <StaticRoutesPage />
    </TooltipProvider>,
  );
}

test('routes as LuCI shows them, each with whether it’s in use; the VPN’s route is its page’s', async () => {
  const screen = await draw();
  const table = screen.getByRole('table', { name: 'Static routes' });
  await expect.element(table.getByText('10.98.0.0/16')).toBeVisible();
  await expect.element(table.getByText('In use')).toBeVisible();
  await expect.element(table.getByRole('link', { name: 'Send through a VPN' })).toBeVisible();
  // only the route of your own has a switch and an Edit button
  expect(document.querySelectorAll('table[aria-label="Static routes"] [role="switch"]')).toHaveLength(1);
  await expect.element(table.getByRole('button', { name: 'Edit 0.0.0.0/0' })).not.toBeInTheDocument();
});

test('a new route: an unnamed section with what was typed, applied at once', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Add a route' }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'Network' }).fill('10.0.20.0/24');
  await sheet.getByRole('textbox', { name: 'Gateway' }).fill('192.168.1.2');
  await sheet.getByRole('button', { name: 'Add the route' }).click();
  await expect
    .poll(() => router.writes)
    .toEqual([
      'add {"config":"network","type":"route","values":{"interface":"lan","target":"10.0.20.0/24","gateway":"192.168.1.2"}}',
      'apply {"rollback":false}',
    ]);
});

test('a wrong gateway is said, and Save waits for it', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Add a route' }).click();
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'Network' }).fill('10.0.20.0/24');
  await sheet.getByRole('textbox', { name: 'Gateway' }).fill('fd00::2');
  await expect.element(sheet.getByText('An IPv4 address, such as 192.168.1.2.')).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Add the route' })).toBeDisabled();
});

test('the switch turns a route off, leaving the rest of it as it was', async () => {
  const screen = await draw();
  await screen.getByRole('switch', { name: '10.98.0.0/16 on' }).click();
  await expect
    .poll(() => router.writes)
    .toEqual(['set {"config":"network","section":"cfg01","values":{"disabled":"1"}}', 'apply {"rollback":false}']);
});
