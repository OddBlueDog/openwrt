// Remote access's devices in a real browser, against the pretend router's
// busy household (three WireGuard peers, WireGuard on): listed in the
// config's order, a click on a row or its open button opens the device's
// sheet, on a phone each device is a button; adding an OpenVPN device asks
// the router for its certificate and turns the OpenVPN server on, saying
// that WireGuard is already running; and a router without MilkFlint's
// OpenVPN part says so.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { RemoteAccessPage } from '@/features/remote-access/page';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';

/** What the pretend router's OpenVPN part does: there or not, and the calls it was asked. */
const ovpn = vi.hoisted(() => ({ there: true, calls: [] as string[] }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      // OpenVPN is in the image (its config is there), with no server set up yet
      if (object === 'uci' && method === 'get' && params['config'] === 'openvpn') return schema.parse({ values: {} });
      if (object === 'milkflint.openvpn') {
        if (!ovpn.there) throw new real.UbusError(object, method, real.UbusStatus.notFound);
        const which = params['device'] ?? params['server'];
        ovpn.calls.push(typeof which === 'string' ? `${method} ${which}` : method);
        if (method === 'status') return schema.parse({ installed: true, dco_available: true, now: 0, instances: {} });
        if (method === 'server_setup') return schema.parse({ server_cn: 'ovpn_in-server', created: true });
        if (method === 'device_new') return schema.parse({ ok: true });
      }
      const { answer } = await import('./router');
      const raw = answer('busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

beforeEach(() => {
  ovpn.there = true;
  ovpn.calls = [];
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

async function draw(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/remote-access';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <RemoteAccessPage />
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('heading', { name: 'Devices' })).toBeVisible();
  return screen;
}

test('the devices in the config’s order; a row, or its open button, opens the device', async () => {
  const screen = await draw();
  const table = screen.getByRole('table', { name: 'Devices' });
  await expect.element(table).toBeVisible();
  const names = [...table.element().querySelectorAll('tbody tr')].map((tr) => tr.querySelector('td')?.textContent);
  expect(names).toEqual(['Sam’s iPhone 15 Pro Max', 'Work laptop', 'Alex’s Pixel']);
  // no heading sorts: a few devices, as they were added
  expect(table.getByRole('columnheader').getByRole('button').elements()).toHaveLength(0);

  await table.getByRole('cell', { name: 'Work laptop' }).click();
  await expect.element(page.getByRole('dialog', { name: 'Work laptop' })).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await expect.element(page.getByRole('dialog')).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Open Alex’s Pixel' }).click();
  await expect.element(page.getByRole('dialog', { name: 'Alex’s Pixel' })).toBeVisible();
});

test('on a phone, each device is a button that opens it', async () => {
  await page.viewport(390, 900);
  const screen = await draw();
  expect(screen.getByRole('table').elements()).toHaveLength(0);
  const list = screen.getByRole('list', { name: 'Devices' });
  expect(list.getByRole('button').elements()).toHaveLength(3);
  await list.getByRole('button', { name: /^Work laptop/ }).click();
  await expect.element(page.getByRole('dialog', { name: 'Work laptop' })).toBeVisible();
});

test('adding an OpenVPN device makes its certificate, turns the server on and says WireGuard already runs', async () => {
  const screen = await draw();
  await screen.getByRole('button', { name: 'Add a device' }).click();
  const sheet = page.getByRole('dialog', { name: 'Add a device' });
  await expect.element(sheet).toBeVisible();
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Mac mini');
  // WireGuard is the one picked, and on already: nothing to warn of
  await expect.element(sheet.getByRole('radio', { name: /WireGuard/ })).toHaveAttribute('aria-checked', 'true');
  await expect.element(sheet.getByText(/Curve25519 key pair and a separate 256-bit preshared key/)).toBeVisible();
  expect(sheet.getByText(/already running/).elements()).toHaveLength(0);

  await sheet.getByRole('radio', { name: /OpenVPN/ }).click();
  expect(sheet.getByText(/256-bit preshared key/).elements()).toHaveLength(0);
  await expect.element(sheet.getByText(/Adding it turns the OpenVPN server on, on UDP port 1194/)).toBeVisible();
  await expect.element(sheet.getByText(/WireGuard remote access is already running/)).toBeVisible();
  await expect.element(sheet.getByText(/OpenVPN takes the most/)).toBeVisible();

  await sheet.getByRole('button', { name: 'Add', exact: true }).click();
  await expect.element(page.getByRole('dialog', { name: 'Add a device' })).not.toBeInTheDocument();
  expect(ovpn.calls).toContain('server_setup ovpn_in');
  expect(ovpn.calls.some((c) => /^device_new ovpn_in_[0-9a-f]{8}$/.test(c))).toBe(true);

  const table = screen.getByRole('table', { name: 'Devices' });
  const row = table.getByRole('row', { name: /Mac mini/ });
  await expect.element(row).toBeVisible();
  await expect.element(row.getByRole('cell', { name: 'OpenVPN', exact: true })).toBeVisible();
  await expect.element(row.getByText('Not saved yet')).toBeVisible();
  // its server's switch is on now, with the same note beside it, and a save to make
  await expect.element(screen.getByRole('switch', { name: 'OpenVPN' })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: /Save/ })).toBeVisible();

  // its sheet says the file comes after the save
  await row.click();
  const its = page.getByRole('dialog', { name: 'Mac mini' });
  await expect.element(its.getByText(/Save first: its file shows here/)).toBeVisible();
});

test('turning OpenVPN on in the settings says WireGuard already runs', async () => {
  const screen = await draw();
  const on = screen.getByRole('switch', { name: 'OpenVPN' });
  await expect.element(on).not.toBeChecked();
  expect(screen.getByText(/already running/).elements()).toHaveLength(0);
  await on.click();
  await expect.element(screen.getByText(/WireGuard remote access is already running/)).toBeVisible();
  // and the guest networks each have their switch
  await expect.element(screen.getByRole('switch', { name: 'Visitors' })).toBeVisible();
});

test('without MilkFlint’s OpenVPN part on the router, adding an OpenVPN device says so', async () => {
  ovpn.there = false;
  const screen = await draw();
  await screen.getByRole('button', { name: 'Add a device' }).click();
  const sheet = page.getByRole('dialog', { name: 'Add a device' });
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Mac mini');
  await sheet.getByRole('radio', { name: /OpenVPN/ }).click();
  await sheet.getByRole('button', { name: 'Add', exact: true }).click();
  await expect.element(sheet.getByText(/its OpenVPN part \(milkflint\.openvpn\) didn’t answer/)).toBeVisible();
  // nothing was added
  await userEvent.keyboard('{Escape}');
  expect(screen.getByRole('row', { name: /Mac mini/ }).elements()).toHaveLength(0);
});
