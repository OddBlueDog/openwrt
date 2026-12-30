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
const ovpn = vi.hoisted(() => ({
  there: true,
  awg: true,
  enabled: false,
  long: false,
  both: false,
  busy: false,
  calls: [] as string[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      // OpenVPN is in the image (its config is there), with no server set up yet
      if (object === 'uci' && method === 'get' && params['config'] === 'openvpn')
        return schema.parse({
          values: ovpn.both
            ? { ovpn_in: { '.type': 'openvpn', '.name': 'ovpn_in', enabled: '1', server: '10.121.88.0 255.255.255.0' } }
            : {},
        });
      if (object === 'milkflint.openvpn') {
        if (!ovpn.there) throw new real.UbusError(object, method, real.UbusStatus.notFound);
        const which = params['device'] ?? params['server'];
        ovpn.calls.push(typeof which === 'string' ? `${method} ${which}` : method);
        if (method === 'status')
          return schema.parse({
            installed: true,
            dco_available: true,
            now: 0,
            instances: ovpn.both ? { ovpn_in: { running: true, device_up: true, server: { clients: [] } } } : {},
          });
        if (method === 'server_setup') return schema.parse({ server_cn: 'ovpn_in-server', created: true });
        if (method === 'device_new') return schema.parse({ ok: true });
      }
      if (object === 'milkflint.vpn' && method === 'udp_ports' && ovpn.busy) return schema.parse({ ports: [1194] });
      const { answer } = await import('./router');
      const raw = answer('busy', object, method, params);
      if (object === 'milkflint.vpn' && method === 'status' && ovpn.awg) {
        const status = raw as { interfaces: { name: string }[] };
        return schema.parse({
          ...status,
          amneziawg: true,
          interfaces: status.interfaces.map((i) => (i.name === 'wg_in' && ovpn.enabled ? { ...i, amneziawg: true } : i)),
        });
      }
      if (object === 'uci' && method === 'get' && params['config'] === 'network' && ovpn.enabled) {
        const { values } = raw as { values: Record<string, Record<string, unknown>> };
        return schema.parse({
          values: {
            ...values,
            wg_in: {
              ...values['wg_in'],
              proto: 'amneziawg',
              awg_jc: '6',
              awg_jmin: '8',
              awg_jmax: '80',
              awg_s1: '55',
              awg_s2: '65',
              awg_h1: '100',
              awg_h2: '200',
              awg_h3: '300',
              awg_h4: '400',
              ...(ovpn.long ? { awg_i1: '<b 0x' + 'aa'.repeat(250) + '>' } : {}),
            },
            peer1: { ...values['peer1'], private_key: 'a'.repeat(42) + 'A=' },
          },
        });
      }
      if (object === 'uci' && method === 'get' && params['config'] === 'milkflint' && ovpn.enabled)
        return schema.parse({
          values: { remote_access: { '.type': 'remote_access', '.name': 'remote_access', endpoint: 'home.example.org' } },
        });
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
  };
});

beforeEach(() => {
  ovpn.there = true;
  ovpn.awg = true;
  ovpn.enabled = ovpn.long = ovpn.both = ovpn.busy = false;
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

  // WireGuard is the one picked, and on already: nothing to warn of
  await expect.element(sheet.getByRole('heading', { name: 'WireGuard' })).toBeVisible();
  await expect.element(sheet.getByText(/Curve25519 key pair and a separate 256-bit preshared key/)).toBeVisible();
  expect(sheet.getByText(/already running/).elements()).toHaveLength(0);

  await userEvent.keyboard('{Escape}');
  await screen.getByRole('tab', { name: 'OpenVPN' }).click();
  await expect.element(screen.getByRole('button', { name: 'Open Work laptop' })).not.toBeInTheDocument();
  await screen.getByRole('button', { name: 'Add a device' }).click();
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Mac mini');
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

test('a busy OpenVPN port blocks enabling it but still lets the user turn off WireGuard', async () => {
  ovpn.busy = true;
  const screen = await draw();
  await screen.getByRole('switch', { name: 'WireGuard', exact: true }).click();
  const save = screen.getByRole('button', { name: /Save/ });
  await expect.element(save).toBeEnabled();
  await screen.getByRole('tab', { name: 'OpenVPN' }).click();
  const on = screen.getByRole('switch', { name: 'OpenVPN' });
  await on.click();
  await expect.element(save).toBeDisabled();
  await on.click();
  await expect.element(save).toBeEnabled();
});

test('turning OpenVPN on in the settings says WireGuard already runs', async () => {
  const screen = await draw();
  await screen.getByRole('tab', { name: 'OpenVPN' }).click();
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
  await screen.getByRole('tab', { name: 'OpenVPN' }).click();
  await screen.getByRole('button', { name: 'Add a device' }).click();
  const sheet = page.getByRole('dialog', { name: 'Add a device' });
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Mac mini');
  await sheet.getByRole('button', { name: 'Add', exact: true }).click();
  await expect.element(sheet.getByText(/its OpenVPN part \(milkflint\.openvpn\) didn’t answer/)).toBeVisible();
  // nothing was added
  await userEvent.keyboard('{Escape}');
  expect(screen.getByRole('row', { name: /Mac mini/ }).elements()).toHaveLength(0);
});
test('tabs distinguish live and pending changes and keep one set of parameters across switches', async () => {
  await page.viewport(375, 700);
  const screen = await draw();
  const wg = screen.getByRole('tab', { name: 'WireGuard' });
  const ov = screen.getByRole('tab', { name: 'OpenVPN' });
  await expect.element(wg).toHaveAttribute('aria-selected', 'true');
  await expect.element(wg).toHaveAccessibleDescription(/On · UDP 51820/);
  await expect.element(ov).toHaveAccessibleDescription('Off');
  const toggle = screen.getByRole('switch', { name: 'AmneziaWG obfuscation' });
  await expect.element(toggle).not.toBeChecked();
  await toggle.click();
  await expect.element(screen.getByText(/give each device its updated profile/)).toBeVisible();
  await screen.getByText('AmneziaWG parameters').click();
  const params = screen.getByText(/Jc = [0-9]+/).element().textContent;
  expect(params).toMatch(/H4 = [0-9]+/);
  expect(params).not.toMatch(/PrivateKey|PresharedKey/);
  await expect.element(wg).toHaveAccessibleDescription(/On · Not saved yet/);
  await wg.click();
  await userEvent.keyboard('{ArrowRight}');
  await expect.element(ov).toHaveAttribute('aria-selected', 'true');
  expect(window.location.hash).toBe('#/remote-access/openvpn');
  expect(toggle.query()).toBeNull();
  await screen.getByRole('switch', { name: 'OpenVPN' }).click();
  await expect.element(ov).toHaveAccessibleDescription('Off · Not saved yet');
  await wg.click();
  await expect.element(toggle).toBeChecked();
  await screen.getByText('AmneziaWG parameters').click();
  expect(screen.getByText(/Jc = [0-9]+/).element().textContent).toBe(params);
  await toggle.click();
  await expect.element(wg).toHaveAccessibleDescription(/On · UDP 51820/);
  await ov.click();
  await expect.element(screen.getByRole('switch', { name: 'OpenVPN' })).toBeChecked();
});

test('an older image keeps WireGuard usable and cannot turn on obfuscation', async () => {
  ovpn.awg = false;
  const screen = await draw();
  await expect.element(screen.getByRole('switch', { name: 'AmneziaWG obfuscation' })).toBeDisabled();
  await expect.element(screen.getByRole('switch', { name: 'WireGuard', exact: true })).toBeEnabled();
});
test('both live servers show a shared resource notice, and the saved profile uses the right app, QR code and file', async () => {
  ovpn.enabled = ovpn.both = true;
  const screen = await draw();
  const wg = screen.getByRole('tab', { name: 'WireGuard' });
  const ov = screen.getByRole('tab', { name: 'OpenVPN' });
  await expect.element(wg).toHaveAccessibleDescription('On · AmneziaWG');
  await expect.element(ov).toHaveAccessibleDescription('On · UDP 1194');
  await expect.element(screen.getByText(/Both servers are on/)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Remove both servers' })).toBeVisible();
  await screen.getByRole('button', { name: 'Open Work laptop' }).click();
  const sheet = page.getByRole('dialog', { name: 'Work laptop' });
  await expect.element(sheet.getByRole('img', { name: 'QR code with the AmneziaWG config for Work laptop' })).toBeVisible();
  await expect.element(sheet.getByText(/H4 = 400/)).toBeVisible();
  await expect.element(sheet.getByText(/Scan the QR code or import the file in an AmneziaWG app/)).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: /Download .*\.conf/ })).toBeVisible();
});

test('an oversized profile explains how to connect without a QR code and still offers the complete file', async () => {
  ovpn.enabled = ovpn.long = true;
  const screen = await draw();
  await screen.getByRole('button', { name: 'Open Work laptop' }).click();
  const sheet = page.getByRole('dialog', { name: 'Work laptop' });
  await expect.element(sheet.getByText(/too long for a QR code/)).toBeVisible();
  expect(sheet.getByRole('img', { name: /QR code/ }).query()).toBeNull();
  await expect.element(sheet.getByText(/I1 = <b 0x/)).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: /Download .*\.conf/ })).toBeVisible();
});
