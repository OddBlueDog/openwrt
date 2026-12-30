// The VPN page (Send through a VPN) in a real browser, against the pretend
// router's busy household with tunnels added to its config. No tunnel says so
// and offers Add a tunnel, whose sheet takes a pasted WireGuard config (Read it
// in, then who uses it and the rest, then Add tunnel applies the new tunnel at
// once) or, where the firmware has OpenVPN, a chosen .ovpn file the router
// reads (a username and password if it asks for them). Tunnels are listed in
// order, each moving up and down, switching on and off (a note about the
// processor and memory when another VPN is on) and opening its sheet, whose
// Remove asks first. The sheet's Name field, a WireGuard tunnel's profiles
// (shared, one running in a tunnel at most, each tunnel with its own
// pointer), the notes for a tunnel set up by an earlier MilkFlint or edited
// outside the page, and the sites that go direct: offered only where dnsmasq
// can fill the sets, cleaned as typed, kept in dhcp's list, with what's wrong
// and the notes in the field's description.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page, userEvent, type Locator } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { loadClient } from '@/features/vpn-client/api';
import { blankTunnel, type TunnelForm, wanted } from '@/features/vpn-client/model';
import { VpnClientPage } from '@/features/vpn-client/page';
import { formOf, profileToSection } from '@/features/vpn-client/profiles';
import type * as Ubus from '@/lib/ubus';
import { NOW } from './fixtures';
import { renderWithProviders } from './render';

interface Sent {
  object: string;
  method: string;
  params: Record<string, unknown>;
}
const sent = vi.hoisted(() => [] as Sent[]);

interface Held {
  config: string;
  type: string;
  name: string;
  values: Record<string, string | string[]>;
}

/** What the pretend router holds beyond the busy household: the tunnels' sections, the profiles, OpenVPN and its answers. */
const fx = vi.hoisted(() => ({
  /** the sections of the tunnels, as a save of them writes them */
  held: [] as Held[],
  /** the profiles and their pointer */
  extra: [] as Held[],
  /** the firmware has OpenVPN (milkflint.openvpn status, the openvpn config) */
  ovpn: false,
  awg: false,
  /** what milkflint.openvpn client_import answers */
  imported: undefined as Record<string, unknown> | undefined,
  /** the next uci apply fails */
  failApply: false,
  /** the router's dnsmasq can fill nftables sets (milkflint.vpn status) */
  nftset: false,
  /** while set, the config reads wait for it: a slow reload */
  gate: undefined as Promise<void> | undefined,
  /** the writes the router has applied, replayed over what it answers */
  applied: [] as Sent[],
  pending: [] as Sent[],
}));

/** The config as the writes applied so far leave it (set, add, delete of a section or of options). */
function replay(raw: unknown, config: string): unknown {
  const values = (raw as { values: Record<string, Record<string, unknown>> }).values;
  for (const c of fx.applied) {
    if (c.params['config'] !== config) continue;
    const section = c.params['section'];
    const given = (c.params['values'] ?? {}) as Record<string, unknown>;
    if (c.method === 'add' && typeof c.params['name'] === 'string') {
      const old = values[c.params['name']];
      values[c.params['name']] = {
        '.anonymous': false,
        '.type': c.params['type'],
        '.name': c.params['name'],
        '.index': old?.['.index'] ?? Object.keys(values).length,
        ...old,
        ...given,
      };
    } else if (c.method === 'set' && typeof section === 'string' && values[section] !== undefined) {
      Object.assign(values[section], given);
    } else if (c.method === 'delete' && typeof section === 'string') {
      const options = c.params['options'];
      if (Array.isArray(options)) for (const o of options) Reflect.deleteProperty(values[section] ?? {}, String(o));
      else Reflect.deleteProperty(values, section);
    }
  }
  return raw;
}

/** A config with the sections the test put in it. */
function withHeld(raw: unknown, config: string): unknown {
  const values = (raw as { values: Record<string, unknown> }).values;
  for (const s of [...fx.held, ...fx.extra]) {
    if (s.config !== config) continue;
    values[s.name] = { '.anonymous': false, '.type': s.type, '.name': s.name, '.index': Object.keys(values).length, ...s.values };
  }
  return raw;
}

const CONFIGS = ['network', 'firewall', 'sqm', 'milkflint', 'dhcp', 'openvpn'];

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    call: async (object: string, method: string, params: Record<string, unknown>, schema: { parse: (v: unknown) => unknown }) => {
      const { answer } = await import('./router');
      if (object === 'uci' && method === 'get' && fx.gate !== undefined) await fx.gate;
      let raw: unknown;
      if (object === 'milkflint.openvpn') {
        if (method === 'status') raw = { installed: fx.ovpn, now: NOW, instances: {} };
        if (method === 'client_import') {
          sent.push({ object, method, params });
          raw = fx.imported;
        }
      } else raw = answer('busy', object, method, params);
      if (object === 'uci' && method === 'get') {
        const config = String(params['config']);
        if (config === 'openvpn' && fx.ovpn) raw = { values: {} };
        if (CONFIGS.includes(config) && raw !== undefined) raw = replay(withHeld(raw, config), config);
      }
      if (object === 'uci' && method === 'changes') raw = { changes: {} };
      if (object === 'milkflint.vpn' && method === 'status' && fx.awg) raw = { ...(raw as object), amneziawg: true };
      if (object === 'milkflint.vpn' && method === 'status' && fx.nftset) raw = { ...(raw as object), nftset: true };
      // no /etc/config/openvpn: rpcd's answer for a config that isn't there
      if (raw === undefined && object === 'uci' && method === 'get' && params['config'] === 'openvpn')
        throw new real.UbusError(object, method, real.UbusStatus.notFound);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema.parse(raw);
    },
    exec: (object: string, method: string, given?: Record<string, unknown>) => {
      const params = given ?? {};
      sent.push({ object, method, params });
      if (object === 'uci' && method === 'revert') fx.pending = fx.pending.filter((c) => c.params['config'] !== params['config']);
      if (object === 'uci' && ['set', 'add', 'delete'].includes(method)) fx.pending.push({ object, method, params });
      if (object === 'uci' && method === 'apply') {
        if (fx.failApply) return Promise.reject(new Error('apply failed'));
        fx.applied.push(...fx.pending);
        fx.pending = [];
      }
      return Promise.resolve();
    },
  };
});

beforeEach(() => {
  sent.length = 0;
  fx.held = [];
  fx.extra = [];
  fx.ovpn = false;
  fx.awg = false;
  fx.imported = undefined;
  fx.failApply = false;
  fx.nftset = false;
  fx.gate = undefined;
  fx.applied = [];
  fx.pending = [];
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
});

async function drawPage(): Promise<Awaited<ReturnType<typeof renderWithProviders>>> {
  window.location.hash = '#/vpn-client';
  const screen = await renderWithProviders(
    <TooltipProvider>
      <VpnClientPage />
    </TooltipProvider>,
  );
  await expect.element(screen.getByRole('button', { name: 'Add a tunnel' })).toBeVisible();
  return screen;
}

const applies = (): Sent[] => sent.filter((c) => c.object === 'uci' && c.method === 'apply');
const staged = (): Sent[] =>
  sent.filter((c) => c.object === 'uci' && (c.method === 'set' || c.method === 'add' || c.method === 'delete'));
const values = (c: Sent): Record<string, unknown> => (c.params['values'] ?? {}) as Record<string, unknown>;
/** What was staged for a section of a config: `add` names it, the others point at it. */
const forSection = (config: string, name: string): Sent[] =>
  staged().filter((c) => c.params['config'] === config && (c.params['section'] === name || c.params['name'] === name));
const inDhcp = (): Sent[] => staged().filter((c) => c.params['config'] === 'dhcp');

// ---- what the pretend router holds ----

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const MAC = 'aa:00:00:00:01:20';

/** A WireGuard tunnel as the page saves one, no Smart Queue or DNS of its own to explain. */
const wgTunnel = (name: string, slot: number, over: Partial<TunnelForm> = {}): TunnelForm => ({
  ...blankTunnel('wireguard', name, slot, { wanRates: undefined, sqm: false }),
  privateKey: KEY,
  addresses: ['10.64.12.7/32'],
  publicKey: OTHER,
  endpointHost: `${name.replace('_', '-')}.example.com`,
  endpointPort: '51820',
  useVpnDns: false,
  shaper: false,
  ...over,
});

/** An OpenVPN tunnel as the page saves one after a .ovpn was read in. */
const ovpnTunnel = (name: string, slot: number, over: Partial<TunnelForm> = {}): TunnelForm => ({
  ...blankTunnel('openvpn', name, slot, { wanRates: undefined, sqm: false }),
  ovpnConfig: `/etc/openvpn/milkflint/${name}.ovpn`,
  ovpnServer: 'nl1.example.com 1194 (UDP)',
  useVpnDns: false,
  shaper: false,
  ...over,
});

/** The router holds what saving these tunnels (and sites that go direct) writes, as the page reads it back. */
async function hold(tunnels: TunnelForm[], opts: { direct?: string[]; legacy?: boolean } = {}): Promise<void> {
  fx.held = [];
  const base = await loadClient();
  const direct = opts.direct ?? [];
  const sections = wanted(tunnels, direct, { ...base, tunnels, direct }).map((w): Held => ({
    config: w.config,
    type: w.type,
    name: w.name,
    // uci keeps neither an unset option nor an empty list
    values: Object.fromEntries(
      Object.entries(w.values).filter((e): e is [string, string | string[]] => e[1] !== undefined && e[1].length > 0),
    ),
  }));
  // as one tunnel was kept before there were several: no meta of its own, no order, its DNS in vpn_client
  fx.held =
    opts.legacy === true
      ? [
          ...sections.filter((s) => s.config !== 'milkflint'),
          { config: 'milkflint', type: 'vpn_client', name: 'vpn_client', values: { use_vpn_dns: '0' } },
        ]
      : sections;
}

/** A profile as the page keeps one, from a tunnel's settings. */
function profile(id: string, name: string, t: TunnelForm): void {
  fx.extra.push({
    config: 'milkflint',
    type: 'vpn_profile',
    name: id,
    values: profileToSection(name, formOf(t)),
  });
}

/** milkflint.vpn_profiles: which profile each tunnel runs (active for wg_out, active_<tunnel> for the others). */
function pointers(options: Record<string, string>): void {
  fx.extra.push({ config: 'milkflint', type: 'vpn_profiles', name: 'vpn_profiles', values: options });
}

const SWEDEN = (over: Partial<TunnelForm> = {}): TunnelForm =>
  wgTunnel('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC], ...over });
const WORK = (over: Partial<TunnelForm> = {}): TunnelForm => wgTunnel('wg_out2', 2, { label: 'Work', who: 'all', ...over });

const CONF = [
  '[Interface]',
  `PrivateKey = ${KEY}`,
  'Address = 10.2.0.2/32',
  'DNS = 10.2.0.1',
  '',
  '[Peer]',
  `PublicKey = ${OTHER}`,
  'Endpoint = x.example.net:51821',
  'AllowedIPs = 0.0.0.0/0',
  '',
].join('\n');

// ---- no tunnel, and adding one ----

test('with no tunnel it says so, and Add a tunnel opens the sheet for a provider’s config', async () => {
  const screen = await drawPage();
  await expect.element(screen.getByText('No VPN set up yet')).toBeVisible();
  expect(screen.getByRole('table', { name: 'VPN tunnels, highest first' }).query()).toBeNull();
  // nothing of the sites that go direct or what a tunnel sets up without a tunnel
  expect(screen.getByText('Sites that go direct').query()).toBeNull();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await expect.element(sheet.getByText('The provider’s file')).toBeVisible();
  await expect.element(sheet.getByRole('textbox', { name: 'The WireGuard config' })).toBeVisible();
  // only WireGuard here: no choice of kind
  expect(sheet.getByRole('radiogroup', { name: 'Kind of VPN' }).query()).toBeNull();
  // and nothing to add until a config is read in
  await expect.element(sheet.getByRole('button', { name: 'Read it in' })).toBeDisabled();
  await expect.element(sheet.getByRole('button', { name: 'Add tunnel' })).toBeDisabled();
  expect(sheet.getByText('Who uses it').query()).toBeNull();
  await expect.element(sheet.getByText('Still needed: the provider’s config.')).toBeVisible();
  expect(staged()).toEqual([]);
});

test('a pasted WireGuard config is read in, shows who uses it and the rest, and Add tunnel applies wg_out at once', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('textbox', { name: 'The WireGuard config' }).fill(CONF);
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  // the rest of the sheet, and what was read
  await expect.element(sheet.getByText(/Read in: /)).toBeVisible();
  await expect.element(sheet.getByText('Who uses it', { exact: true })).toBeVisible();
  await expect.element(sheet.getByText('Protection and speed')).toBeVisible();
  await expect.element(sheet.getByText('The provider’s server')).toBeVisible();
  await expect.element(sheet.getByRole('textbox', { name: 'Server', exact: true })).toHaveValue('x.example.net');
  await expect.element(sheet.getByRole('textbox', { name: 'Port' })).toHaveValue('51821');
  // the Name field comes with the file
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Sweden');
  expect(applies()).toHaveLength(0);
  await sheet.getByRole('button', { name: 'Add tunnel' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const iface = staged().find((c) => c.method === 'add' && c.params['config'] === 'network' && c.params['name'] === 'wg_out');
  expect(iface?.params['type']).toBe('interface');
  expect(values(iface ?? { object: '', method: '', params: {} })).toMatchObject({ proto: 'wireguard', private_key: KEY });
  const meta = staged().find((c) => c.method === 'add' && c.params['config'] === 'milkflint' && c.params['name'] === 'wg_out');
  expect(meta?.params['type']).toBe('vpn_tunnel');
  expect(values(meta ?? { object: '', method: '', params: {} })).toMatchObject({ label: 'Sweden', who: 'all' });
  // the peer, its order and the rest of its parts
  const peer = staged().find((c) => c.method === 'add' && c.params['type'] === 'wireguard_wg_out');
  expect(values(peer ?? { object: '', method: '', params: {} })).toMatchObject({
    public_key: OTHER,
    endpoint_host: 'x.example.net',
    endpoint_port: '51821',
  });
  expect(forSection('milkflint', 'vpn_tunnels').map((c) => values(c)['order'])).toEqual([['wg_out']]);
  expect(staged().some((c) => c.params['config'] === 'firewall' && c.params['name'] === 'wg_out_mark_lan')).toBe(true);
  // the sheet closes, and the new tunnel is listed
  await expect.element(screen.getByText('Saved and applied')).toBeVisible();
  expect(screen.getByRole('dialog', { name: 'Add a tunnel' }).query()).toBeNull();
  const table = screen.getByRole('table', { name: 'VPN tunnels, highest first' });
  await expect.element(table.getByText('Sweden', { exact: true })).toBeVisible();
  expect(screen.getByText('No VPN set up yet').query()).toBeNull();
});

test('a config that isn’t WireGuard’s says what is wrong and keeps the sheet as it was', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('textbox', { name: 'The WireGuard config' }).fill('this is not a config');
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  await expect.element(sheet.getByRole('textbox', { name: 'The WireGuard config' })).toHaveValue('this is not a config');
  expect(sheet.getByText('Who uses it', { exact: true }).query()).toBeNull();
  await expect.element(sheet.getByRole('button', { name: 'Add tunnel' })).toBeDisabled();
  expect(staged()).toEqual([]);
});

test('a save that fails keeps the sheet open and says why', async () => {
  fx.failApply = true;
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('textbox', { name: 'The WireGuard config' }).fill(CONF);
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  await sheet.getByRole('button', { name: 'Add tunnel' }).click();
  await expect.element(sheet.getByText('apply failed')).toBeVisible();
  await expect.element(screen.getByRole('dialog', { name: 'Add a tunnel' })).toBeVisible();
});

test('where the firmware has OpenVPN, the sheet offers the kind, and OpenVPN asks for the provider’s .ovpn file', async () => {
  fx.ovpn = true;
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  const kind = sheet.getByRole('radiogroup', { name: 'Kind of VPN' });
  await expect.element(kind.getByRole('radio', { name: /WireGuard/ })).toBeChecked();
  await expect.element(sheet.getByRole('textbox', { name: 'The WireGuard config' })).toBeVisible();
  await kind.getByRole('radio', { name: /OpenVPN/ }).click();
  await expect.element(sheet.getByText('Choose the provider’s .ovpn file')).toBeVisible();
  expect(sheet.getByRole('textbox', { name: 'The WireGuard config' }).query()).toBeNull();
  // and back
  await kind.getByRole('radio', { name: /WireGuard/ }).click();
  await expect.element(sheet.getByRole('textbox', { name: 'The WireGuard config' })).toBeVisible();
});

test('a chosen .ovpn is checked by the router; one that asks for a username and password shows both, and Add tunnel waits for them', async () => {
  fx.ovpn = true;
  fx.imported = {
    path: '/etc/openvpn/milkflint/ovpn_out.ovpn',
    remotes: [{ host: 'nl1.example.com', port: '1194', proto: 'udp' }],
    auth: true,
  };
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('radio', { name: /OpenVPN/ }).click();
  const file = new File(['client\nremote nl1.example.com 1194 udp\nauth-user-pass\n'], 'nl1.ovpn', { type: 'text/plain' });
  await userEvent.upload(sheet.getByLabelText(/Choose the provider’s .ovpn file/), file);
  // the router read it, under the tunnel's own name
  await vi.waitFor(() => {
    expect(sent.filter((c) => c.method === 'client_import')).toHaveLength(1);
  });
  const read = sent.find((c) => c.method === 'client_import');
  expect(read?.params['tunnel']).toBe('ovpn_out');
  expect(String(read?.params['config'])).toContain('remote nl1.example.com 1194 udp');
  await expect.element(sheet.getByText(/Read in: /)).toBeVisible();
  await expect.element(sheet.getByText('nl1.example.com 1194 (UDP)', { exact: true })).toBeVisible();
  const user = sheet.getByRole('textbox', { name: 'Username' });
  const password = sheet.getByLabelText('Password', { exact: true });
  await expect.element(user).toBeVisible();
  await expect.element(password).toBeVisible();
  // no key password: its key isn't locked
  expect(sheet.getByText('Key password').query()).toBeNull();
  await expect.element(sheet.getByRole('button', { name: 'Add tunnel' })).toBeDisabled();
  await user.fill('vpnuser');
  await password.fill('s3cret');
  const add = sheet.getByRole('button', { name: 'Add tunnel' });
  await expect.element(add).toBeEnabled();
  await add.click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const instance = staged().find(
    (c) => c.method === 'add' && c.params['config'] === 'openvpn' && c.params['name'] === 'ovpn_out',
  );
  expect(values(instance ?? { object: '', method: '', params: {} })).toMatchObject({
    config: '/etc/openvpn/milkflint/ovpn_out.ovpn',
    username: 'vpnuser',
    password: 's3cret',
  });
  const iface = staged().find((c) => c.method === 'add' && c.params['config'] === 'network' && c.params['name'] === 'ovpn_out');
  expect(values(iface ?? { object: '', method: '', params: {} })).toMatchObject({ proto: 'none', device: 'ovpn_out' });
});

test('a .ovpn the router can’t use says why in the sheet', async () => {
  fx.ovpn = true;
  fx.imported = { error: 'no-remote' };
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('radio', { name: /OpenVPN/ }).click();
  await userEvent.upload(sheet.getByLabelText(/Choose the provider’s .ovpn file/), new File(['client\n'], 'bad.ovpn'));
  await expect.element(sheet.getByText('It names no server to connect to (no “remote” line).')).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Add tunnel' })).toBeDisabled();
});

// ---- the list ----

const rows = (screen: Awaited<ReturnType<typeof drawPage>>): HTMLElement[] => [
  ...screen.getByRole('table', { name: 'VPN tunnels, highest first' }).element().querySelectorAll<HTMLElement>('tbody tr'),
];

test('one tunnel: the answer says how it is doing, and the row has no order to change', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  // the pretend router's WireGuard status has wg_out up
  await expect.element(screen.getByText('Connected through Sweden')).toBeVisible();
  const table = screen.getByRole('table', { name: 'VPN tunnels, highest first' });
  await expect.element(table.getByText('Sweden', { exact: true })).toBeVisible();
  await expect.element(table.getByText('Every home device')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Move Sweden down' }).query()).toBeNull();
  // the sites that go direct and what it sets up come with a tunnel
  await expect.element(screen.getByText('Sites that go direct').first()).toBeVisible();
  await expect.element(screen.getByText('What this sets up')).toBeVisible();
});

test('two tunnels are listed in order; the one lower says what the higher one takes', async () => {
  await hold([SWEDEN(), WORK()]);
  const screen = await drawPage();
  await expect.element(screen.getByRole('button', { name: 'Move Sweden down' })).toBeEnabled();
  expect(rows(screen).map((r) => r.textContent)).toEqual([expect.stringContaining('Sweden'), expect.stringContaining('Work')]);
  await expect.element(screen.getByRole('button', { name: 'Move Sweden up' })).toBeDisabled();
  await expect.element(screen.getByRole('button', { name: 'Move Work down' })).toBeDisabled();
  // the table and its cards for a narrow screen both say it
  await expect.element(screen.getByText('Sweden, higher up, takes some of them').first()).toBeVisible();
  // the pretend router has no wg_out2 up: the answer names it
  await expect.element(screen.getByText('Work isn’t connected')).toBeVisible();
});

test('Move down applies the new order at once, and says which tunnel a shared device now uses', async () => {
  await hold([SWEDEN(), WORK()]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Move Sweden down' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(forSection('milkflint', 'vpn_tunnels').map((c) => values(c)['order'])).toEqual([['wg_out2', 'wg_out']]);
  // Work, now first, takes everyone: Sweden's own device is Work's now
  expect(forSection('firewall', 'wg_out_mark_lan').length).toBeGreaterThan(0);
  await expect
    .element(screen.getByText(/Moved Sweden down: a device it and Work both name now goes through Work\./))
    .toBeVisible();
  await vi.waitFor(() => {
    expect(rows(screen).map((r) => r.textContent)).toEqual([expect.stringContaining('Work'), expect.stringContaining('Sweden')]);
  });
});

test('Move up on the lower one does the same the other way', async () => {
  await hold([SWEDEN(), WORK()]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Move Work up' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(forSection('milkflint', 'vpn_tunnels').map((c) => values(c)['order'])).toEqual([['wg_out2', 'wg_out']]);
  await expect.element(screen.getByText(/Moved Work up: a device it and Sweden both name now goes through Work\./)).toBeVisible();
});

test('turning a tunnel off applies at once, with nothing asked; on again asks about the VPN already running, then unsets the off options', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  await screen.getByRole('switch', { name: 'Sweden on' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(screen.getByRole('dialog').query()).toBeNull();
  expect(forSection('network', 'wg_out').some((c) => values(c)['disabled'] === '1')).toBe(true);
  await expect.element(screen.getByText('Every device goes out directly')).toBeVisible();
  sent.length = 0;
  // the pretend router's remote access server is on: it takes its share of the router too
  await screen.getByRole('switch', { name: 'Sweden on' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Turn on Sweden?' });
  await expect.element(dialog.getByText(/WireGuard remote access is already running\./)).toBeVisible();
  expect(applies()).toHaveLength(0);
  await dialog.getByRole('button', { name: 'Turn it on' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(
    forSection('network', 'wg_out').some((c) => c.method === 'delete' && JSON.stringify(c.params['options']) === '["disabled"]'),
  ).toBe(true);
});

test('turning a tunnel on while another VPN is on asks first, and says what it costs in processor and memory', async () => {
  await hold([SWEDEN(), WORK({ enabled: false })]);
  const screen = await drawPage();
  await screen.getByRole('switch', { name: 'Work on' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Turn on Work?' });
  await expect.element(dialog.getByText(/WireGuard remote access and Sweden are already running\./)).toBeVisible();
  await expect.element(dialog.getByText(/more of the router’s processor and memory/)).toBeVisible();
  expect(applies()).toHaveLength(0);
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(screen.getByRole('dialog', { name: 'Turn on Work?' }).query()).toBeNull();
  expect(applies()).toHaveLength(0);
  // and when it's wanted
  await screen.getByRole('switch', { name: 'Work on' }).click();
  await screen.getByRole('dialog', { name: 'Turn on Work?' }).getByRole('button', { name: 'Turn it on' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(
    forSection('network', 'wg_out2').some((c) => c.method === 'delete' && JSON.stringify(c.params['options']) === '["disabled"]'),
  ).toBe(true);
});

test('OpenVPN costs the most: turning an OpenVPN tunnel on says so', async () => {
  fx.ovpn = true;
  await hold([SWEDEN(), ovpnTunnel('ovpn_out', 2, { label: 'Office', enabled: false })]);
  const screen = await drawPage();
  await screen.getByRole('switch', { name: 'Office on' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Turn on Office?' });
  await expect.element(dialog.getByText(/OpenVPN takes the most/)).toBeVisible();
  await expect.element(dialog.getByText(/processor and memory/)).toBeVisible();
});

// ---- a tunnel's sheet ----

test('a row opens its sheet: how it is doing, its name and who uses it', async () => {
  await hold([SWEDEN(), WORK()]);
  const screen = await drawPage();
  // anywhere on the row but its controls
  await screen.getByRole('table', { name: 'VPN tunnels, highest first' }).getByText('Sweden', { exact: true }).click();
  const sheet = screen.getByRole('dialog', { name: 'Sweden' });
  await expect.element(sheet.getByText('Connection')).toBeVisible();
  await expect.element(sheet.getByText('Connected', { exact: true })).toBeVisible();
  await expect.element(sheet.getByRole('textbox', { name: 'Name' })).toHaveValue('Sweden');
  await expect.element(sheet.getByRole('radio', { name: /Only these/ })).toBeChecked();
  await expect.element(sheet.getByText('studio-mac')).toBeVisible();
  // a tunnel that's there isn't added again
  expect(sheet.getByRole('button', { name: 'Add tunnel' }).query()).toBeNull();
  await expect.element(sheet.getByRole('button', { name: 'Save' })).toBeDisabled();
  await sheet.getByRole('button', { name: 'Cancel' }).click();
  expect(screen.getByRole('dialog', { name: 'Sweden' }).query()).toBeNull();
  // the edit button does the same
  await screen.getByRole('button', { name: 'Edit Work' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'Work' })).toBeVisible();
});

test('the Name in a tunnel’s sheet is saved with the tunnel, and the list shows it', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  // the sheet's title is the name, so it follows what's typed
  const sheet = screen.getByRole('dialog');
  await sheet.getByRole('textbox', { name: 'Name' }).fill('Stockholm');
  await expect.element(screen.getByRole('dialog', { name: 'Stockholm' })).toBeVisible();
  await sheet.getByRole('button', { name: 'Save' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(forSection('milkflint', 'wg_out').map((c) => values(c)['label'])).toEqual(['Stockholm']);
  // its label, and the names LuCI shows its firewall rules under: nothing of its routing or interface is rewritten
  expect(staged().map((c) => `${String(c.params['config'])}.${String(c.params['section'])}`)).toEqual([
    'firewall.wg_out_mark_lan',
    'firewall.wg_out_leak_lan',
    'milkflint.wg_out',
  ]);
  expect(forSection('firewall', 'wg_out_mark_lan').map((c) => values(c))).toEqual([{ name: 'Mark-VPN-Stockholm-Home' }]);
  await expect
    .element(screen.getByRole('table', { name: 'VPN tunnels, highest first' }).getByText('Stockholm', { exact: true }))
    .toBeVisible();
  expect(screen.getByRole('dialog', { name: 'Sweden' }).query()).toBeNull();
});

test('changing who uses a tunnel in its sheet is saved with the tunnel’s marks', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Sweden' });
  await sheet.getByRole('radio', { name: /No home devices/ }).click();
  // nobody at all isn't a tunnel: a guest network has to use it
  await expect.element(sheet.getByRole('button', { name: 'Save' })).toBeDisabled();
  await sheet.getByRole('switch', { name: 'Everything on Visitors' }).click();
  await sheet.getByRole('button', { name: 'Save' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(forSection('milkflint', 'wg_out').map((c) => values(c))).toContainEqual(
    expect.objectContaining({ who: 'none', guests: ['guest'] }),
  );
  // the sheet closed, and the list says who now
  await expect.element(screen.getByRole('table', { name: 'VPN tunnels, highest first' }).getByText('Visitors')).toBeVisible();
});

test('Remove asks first, in words, and then removes every part of the tunnel', async () => {
  await hold([SWEDEN({ who: 'all' }), WORK()]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  const confirm = screen.getByRole('dialog', { name: 'Remove Sweden?' });
  await expect.element(confirm.getByText(/routing rules, firewall zone, marks and kill switch/)).toBeVisible();
  await expect.element(confirm.getByText(/To only pause it, turn it off instead\./)).toBeVisible();
  expect(applies()).toHaveLength(0);
  // Cancel leaves it all
  await confirm.getByRole('button', { name: 'Cancel' }).click();
  expect(screen.getByRole('dialog', { name: 'Remove Sweden?' }).query()).toBeNull();
  expect(applies()).toHaveLength(0);
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  await screen.getByRole('dialog', { name: 'Remove Sweden?' }).getByRole('button', { name: 'Remove', exact: true }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const deleted = staged()
    .filter((c) => c.method === 'delete' && c.params['options'] === undefined)
    .map((c) => `${String(c.params['config'])}.${String(c.params['section'])}`);
  for (const gone of [
    'network.wg_out',
    'network.wg_out_server',
    'network.wg_out_via',
    'firewall.wg_out',
    'firewall.wg_out_mark_lan',
    'milkflint.wg_out',
  ])
    expect(deleted, gone).toContain(gone);
  // Work stays, and the order is just it
  expect(deleted.some((d) => d.startsWith('network.wg_out2') || d === 'milkflint.wg_out2')).toBe(false);
  expect(forSection('milkflint', 'vpn_tunnels').map((c) => values(c)['order'])).toEqual([['wg_out2']]);
  await expect
    .element(screen.getByText(/Removed Sweden: its devices go out directly, or through the next tunnel that names them\./))
    .toBeVisible();
  expect(screen.getByRole('dialog').query()).toBeNull();
  await vi.waitFor(() => {
    expect(rows(screen)).toHaveLength(1);
  });
});

test('removing a tunnel that runs a profile keeps the profile, says so, and lets go of its pointer only', async () => {
  const sweden = SWEDEN({ who: 'all' });
  await hold([sweden, WORK()]);
  profile('vpnp_1', 'USA', sweden);
  pointers({ active: 'vpnp_1', active_wg_out2: 'vpnp_2' });
  profile('vpnp_2', 'France', WORK());
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  const confirm = screen.getByRole('dialog', { name: 'Remove Sweden?' });
  await expect.element(confirm.getByText(/Its profile stays, ready for another tunnel\./)).toBeVisible();
  await confirm.getByRole('button', { name: 'Remove', exact: true }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  // neither profile is deleted; wg_out's pointer goes and wg_out2's stays
  expect(staged().some((c) => c.method === 'delete' && String(c.params['section']).startsWith('vpnp_'))).toBe(false);
  expect(forSection('milkflint', 'vpn_profiles').map((c) => [c.method, c.params['options']])).toEqual([['delete', ['active']]]);
});

test('removing an OpenVPN tunnel takes its OpenVPN instance too, and says so', async () => {
  fx.ovpn = true;
  await hold([ovpnTunnel('ovpn_out', 1, { label: 'Office' })]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Office' }).click();
  await screen.getByRole('dialog', { name: 'Office' }).getByRole('button', { name: 'Remove' }).click();
  const confirm = screen.getByRole('dialog', { name: 'Remove Office?' });
  await expect.element(confirm.getByText(/Its interface, its OpenVPN instance, routing rules/)).toBeVisible();
  await confirm.getByRole('button', { name: 'Remove', exact: true }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const deleted = staged()
    .filter((c) => c.method === 'delete' && c.params['options'] === undefined)
    .map((c) => `${String(c.params['config'])}.${String(c.params['section'])}`);
  for (const gone of [
    'openvpn.ovpn_out',
    'network.ovpn_out',
    'network.ovpn_out_default',
    'milkflint.ovpn_out',
    'firewall.ovpn_out',
  ])
    expect(deleted, gone).toContain(gone);
});

test('removing the last tunnel puts the page back to no VPN, and its order goes with it', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  await screen.getByRole('dialog', { name: 'Remove Sweden?' }).getByRole('button', { name: 'Remove', exact: true }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(staged().some((c) => c.method === 'delete' && c.params['section'] === 'vpn_tunnels')).toBe(true);
  await expect.element(screen.getByText('No VPN set up yet')).toBeVisible();
});

// ---- a tunnel's profiles ----

test('profiles: one runs in a tunnel at most; another tunnel can’t use it, and Use fills in the other’s settings', async () => {
  const sweden = SWEDEN({ who: 'all' });
  const france = wgTunnel('wg_out', 1, { endpointHost: 'fr.example.com', who: 'all' });
  await hold([sweden, WORK()]);
  profile('vpnp_1', 'USA', sweden);
  profile('vpnp_2', 'France', france);
  pointers({ active: 'vpnp_1' });
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Work' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Work' });
  const usa = sheet.getByRole('listitem').filter({ hasText: 'USA' });
  const fr = sheet.getByRole('listitem').filter({ hasText: 'France' });
  // Sweden runs USA: it isn't Work's to use
  await expect.element(usa.getByText('Runs in Sweden')).toBeVisible();
  await expect.element(usa.getByRole('button', { name: 'Use' })).toBeDisabled();
  await expect.element(fr.getByRole('button', { name: 'Use' })).toBeEnabled();
  expect(sheet.getByText('Save to switch the tunnel to it.').query()).toBeNull();
  await fr.getByRole('button', { name: 'Use' }).click();
  await expect.element(sheet.getByRole('textbox', { name: 'Server', exact: true })).toHaveValue('fr.example.com');
  await expect.element(sheet.getByText('This tunnel’s')).toBeVisible();
  await expect.element(sheet.getByText('Save to switch the tunnel to it.')).toBeVisible();
  await sheet.getByRole('button', { name: 'Save' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  // this tunnel's own pointer, and the other tunnel's left alone
  const pointer = forSection('milkflint', 'vpn_profiles');
  expect(pointer.map((c) => values(c))).toEqual([{ active_wg_out2: 'vpnp_2' }]);
  expect(forSection('network', 'wg_out2_server').some((c) => values(c)['endpoint_host'] === 'fr.example.com')).toBe(true);
  expect(forSection('network', 'wg_out_server')).toEqual([]);
});

test('Save as a profile saves the tunnel and the profile together, and the tunnel runs it', async () => {
  await hold([SWEDEN({ who: 'all' }), WORK()]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Work' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Work' });
  await expect.element(sheet.getByText('None yet.')).toBeVisible();
  await sheet.getByRole('button', { name: 'Save as a profile' }).click();
  const name = sheet.getByRole('textbox', { name: 'Profile name' });
  await name.fill('Berlin');
  await sheet.getByRole('button', { name: 'Save the tunnel and the profile' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const made = staged().find((c) => c.method === 'add' && c.params['type'] === 'vpn_profile');
  expect(values(made ?? { object: '', method: '', params: {} })).toMatchObject({
    name: 'Berlin',
    endpoint_host: 'wg-out2.example.com',
  });
  expect(forSection('milkflint', 'vpn_profiles').map((c) => values(c))).toEqual([{ active_wg_out2: made?.params['name'] }]);
});

test('Save as a profile while the tunnel runs another leaves that other profile as it was', async () => {
  const sweden = SWEDEN({ who: 'all' });
  await hold([sweden, WORK()]);
  profile('vpnp_1', 'USA', sweden);
  pointers({ active: 'vpnp_1' });
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Sweden' });
  await sheet.getByRole('textbox', { name: 'Server', exact: true }).fill('fr.example.com');
  await sheet.getByRole('button', { name: 'Save as a profile' }).click();
  await sheet.getByRole('textbox', { name: 'Profile name' }).fill('France');
  await sheet.getByRole('button', { name: 'Save the tunnel and the profile' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  // USA keeps its own server: only the new profile holds France's
  expect(forSection('milkflint', 'vpnp_1')).toEqual([]);
  const made = staged().find((c) => c.method === 'add' && c.params['type'] === 'vpn_profile');
  expect(values(made ?? { object: '', method: '', params: {} })).toMatchObject({
    name: 'France',
    endpoint_host: 'fr.example.com',
  });
  expect(forSection('milkflint', 'vpn_profiles').map((c) => values(c))).toEqual([{ active: made?.params['name'] }]);
});

test('deleting a profile a tunnel runs asks first and lets that tunnel go without one', async () => {
  const sweden = SWEDEN({ who: 'all' });
  await hold([sweden, WORK()]);
  profile('vpnp_1', 'USA', sweden);
  pointers({ active: 'vpnp_1' });
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Delete the profile USA' }).click();
  const confirm = screen.getByRole('dialog', { name: 'Delete the profile USA?' });
  await expect.element(confirm.getByText(/A tunnel running it keeps running as it is, without a profile\./)).toBeVisible();
  expect(applies()).toHaveLength(0);
  await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(
    staged()
      .filter((c) => c.method === 'delete' && c.params['options'] === undefined)
      .map((c) => c.params['section']),
  ).toEqual(['vpnp_1']);
  expect(staged().filter((c) => c.method === 'delete' && c.params['options'] !== undefined)).toEqual([
    { object: 'uci', method: 'delete', params: { config: 'milkflint', section: 'vpn_profiles', options: ['active'] } },
  ]);
});

test('an OpenVPN tunnel has no profiles', async () => {
  fx.ovpn = true;
  await hold([ovpnTunnel('ovpn_out', 1, { label: 'Office' })]);
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Office' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Office' });
  await expect.element(sheet.getByText('Connects to')).toBeVisible();
  expect(sheet.getByText('Profiles', { exact: true }).query()).toBeNull();
});

// ---- set up by an earlier MilkFlint, or edited outside the page ----

test('a tunnel set up by an earlier MilkFlint says so and Update writes the new layout, with nothing changing for its devices', async () => {
  await hold([SWEDEN({ who: 'all' })], { legacy: true });
  const screen = await drawPage();
  await expect.element(screen.getByText('Set up by an earlier MilkFlint')).toBeVisible();
  await screen.getByRole('button', { name: 'Update' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(forSection('milkflint', 'vpn_tunnels').length).toBeGreaterThan(0);
  expect(forSection('milkflint', 'wg_out').length).toBeGreaterThan(0);
  expect(staged().some((c) => c.method === 'delete' && c.params['section'] === 'vpn_client')).toBe(true);
  await expect.element(screen.getByText('Updated the tunnel’s parts to the new layout.')).toBeVisible();
  await vi.waitFor(() => {
    expect(screen.getByText('Set up by an earlier MilkFlint').query()).toBeNull();
  });
});

test('a part of a tunnel edited elsewhere is named, and Put back writes it as the page sets it', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  fx.held = fx.held.filter((s) => s.name !== 'wg_out_main');
  const screen = await drawPage();
  await expect.element(screen.getByText('Settings changed outside this page')).toBeVisible();
  await expect.element(screen.getByText(/Some of its parts were edited in LuCI or on another page \(/)).toBeVisible();
  expect(screen.getByText('Set up by an earlier MilkFlint').query()).toBeNull();
  await screen.getByRole('button', { name: 'Put back' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  expect(staged().some((c) => c.method === 'add' && c.params['name'] === 'wg_out_main')).toBe(true);
  await vi.waitFor(() => {
    expect(screen.getByText('Settings changed outside this page').query()).toBeNull();
  });
});

test('a tunnel as the page keeps it has nothing to put back and nothing to update', async () => {
  await hold([SWEDEN({ who: 'all' }), WORK()]);
  const screen = await drawPage();
  await expect.element(screen.getByText('Connected through Sweden').or(screen.getByText('Work isn’t connected'))).toBeVisible();
  expect(screen.getByText('Settings changed outside this page').query()).toBeNull();
  expect(screen.getByText('Set up by an earlier MilkFlint').query()).toBeNull();
});

// ---- sites that go direct ----

test('without a dnsmasq that fills sets, the sites list says to update MilkFlint and has nowhere to type', async () => {
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  await expect
    .element(screen.getByText('This firmware’s DNS can’t do this yet: update MilkFlint to use sites that go direct.'))
    .toBeVisible();
  expect(screen.getByRole('textbox', { name: 'Sites that go direct' }).query()).toBeNull();
  expect(screen.getByRole('region', { name: 'Unsaved changes' }).query()).toBeNull();
});

test('the sites list: cleaned as typed, kept in dhcp’s list, described with what’s wrong and how to type it, and a site taken off only saved', async () => {
  fx.nftset = true;
  await hold([SWEDEN({ who: 'all' })]);
  const screen = await drawPage();
  const field = screen.getByRole('textbox', { name: 'Sites that go direct' });
  await expect.element(screen.getByText(/One site a line, or commas between them/)).toBeVisible();
  await field.fill('https://www.BBC.co.uk/iplayer\nitv.com\nbad_name!');
  await expect.element(screen.getByText('Not a site’s name, left out: bad_name!')).toBeVisible();
  // the field's description: what's wrong first, then the notes
  const described = (): string[] =>
    (field.element().getAttribute('aria-describedby') ?? '')
      .split(' ')
      .map((id) => document.getElementById(id)?.textContent ?? `(no ${id})`);
  expect(described()[0]).toBe('Not a site’s name, left out: bad_name!');
  expect(described().slice(1).join(' ')).toMatch(/One site a line, or commas between them\. Each covers everything under it/);
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const list = inDhcp().find((c) => c.method === 'add' && c.params['name'] === 'wg_out_direct');
  expect(values(list ?? { object: '', method: '', params: {} })['domain']).toEqual(['www.bbc.co.uk', 'itv.com']);
  // each family has its mark: the IPv4 rule leaves the sites' addresses alone, IPv6 has a rule of its own
  expect(forSection('firewall', 'wg_out_mark_lan').map((c) => values(c))).toContainEqual(
    expect.objectContaining({ family: 'ipv4', ipset: '!wg_out_direct4 dest' }),
  );
  expect(forSection('firewall', 'wg_out_mark6_lan').some((c) => c.method === 'add')).toBe(true);
  await expect.element(screen.getByText('Saved and applied')).toBeVisible();
  // read back as kept, with nothing wrong to say
  await expect.element(field).toHaveValue('www.bbc.co.uk\nitv.com');
  expect(described()).toHaveLength(1);
  await field.fill('www.bbc.co.uk');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(2);
  });
  const kept = inDhcp().filter((c) => c.method === 'set' && c.params['section'] === 'wg_out_direct');
  expect(kept.map((c) => values(c)['domain'])).toContainEqual(['www.bbc.co.uk']);
  // the router flushes the sets itself, however the list changed: the page only saves
  await expect.element(screen.getByText('Saved and applied')).toBeVisible();
  expect(sent.filter((c) => c.object === 'milkflint.vpn' && c.method !== 'status')).toEqual([]);
});

test('Remove says the list of sites goes with the last tunnel, and not with one of several', async () => {
  fx.nftset = true;
  await hold([SWEDEN({ who: 'all' })], { direct: ['bbc.co.uk'] });
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Edit Sweden' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  await expect.element(screen.getByText(/The list of sites that go direct goes too\./)).toBeVisible();
  await screen.getByRole('dialog', { name: 'Remove Sweden?' }).getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Cancel' }).click();
  // with a second tunnel the list stays
  await hold([SWEDEN({ who: 'all' }), WORK()], { direct: ['bbc.co.uk'] });
  await cleanup();
  const again = await drawPage();
  await again.getByRole('button', { name: 'Edit Sweden' }).click();
  await again.getByRole('dialog', { name: 'Sweden' }).getByRole('button', { name: 'Remove' }).click();
  await expect.element(again.getByRole('dialog', { name: 'Remove Sweden?' })).toBeVisible();
  expect(again.getByText(/The list of sites that go direct goes too\./).query()).toBeNull();
});

test('a site LuCI added to dhcp’s list is part of the list here', async () => {
  fx.nftset = true;
  await hold([SWEDEN({ who: 'all' })], { direct: ['bbc.co.uk'] });
  // as LuCI could have left it: one more name in the list
  const list = fx.held.find((s) => s.config === 'dhcp' && s.name === 'wg_out_direct');
  if (list === undefined) throw new Error('no wg_out_direct');
  list.values['domain'] = ['bbc.co.uk', 'itv.com'];
  const screen = await drawPage();
  await expect.element(screen.getByRole('textbox', { name: 'Sites that go direct' })).toHaveValue('bbc.co.uk\nitv.com');
});

test('while the page reloads after a Save, its buttons and fields take no new edits', async () => {
  fx.nftset = true;
  await hold([SWEDEN({ who: 'all' }), WORK()]);
  const screen = await drawPage();
  let release: () => void = () => undefined;
  fx.gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const sites = screen.getByRole('textbox', { name: 'Sites that go direct' });
  await sites.fill('bbc.co.uk');
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const add = screen.getByRole('button', { name: 'Add a tunnel' });
  await expect.element(add).toBeDisabled();
  await expect.element(screen.getByRole('button', { name: 'Move Sweden down' })).toBeDisabled();
  await expect.element(screen.getByRole('switch', { name: 'Work on' })).toBeDisabled();
  // waited for: under a full run's load it can come a render after the button
  const fieldset = (): HTMLFieldSetElement | null => sites.element().closest('fieldset');
  await vi.waitFor(() => {
    expect(fieldset()?.disabled).toBe(true);
  });
  release();
  await expect.element(add).toBeEnabled();
  await vi.waitFor(() => {
    expect(fieldset()?.disabled).toBe(false);
  });
});
const OBFUSCATED = CONF.replace(
  '[Interface]',
  '[Interface]\nJc=6\nJmin=8\nJmax=80\nS1=45\nS2=26\nH1=100\nH2=200\nH3=300\nH4=400',
);

test('the WireGuard card says AmneziaWG files work too, on a firmware that has it', async () => {
  fx.ovpn = true;
  const cards = async (): Promise<Locator> => {
    const screen = await drawPage();
    await screen.getByRole('button', { name: 'Add a tunnel' }).click();
    return screen.getByRole('dialog', { name: 'Add a tunnel' });
  };
  let sheet = await cards();
  await expect.element(sheet.getByText(/Most VPN providers offer it/)).toBeVisible();
  expect(sheet.getByText(/AmneziaWG/).elements()).toHaveLength(0);
  await cleanup();
  fx.awg = true;
  sheet = await cards();
  await expect.element(sheet.getByText(/AmneziaWG files work too/)).toBeVisible();
  // once, not again under the cards
  expect(sheet.getByText(/AmneziaWG/).elements()).toHaveLength(1);
});

test('AmneziaWG is detected from the provider file and applied as its own protocol', async () => {
  fx.awg = true;
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await expect.element(sheet.getByText(/AmneziaWG profiles are detected/)).toBeVisible();
  const field = sheet.getByRole('textbox', { name: 'The WireGuard config' });
  await field.fill(OBFUSCATED.replace('H4=400', 'H4=300'));
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  await expect.element(sheet.getByText(/AmneziaWG parameters are incomplete/)).toBeVisible();
  expect(staged()).toEqual([]);
  await field.fill(OBFUSCATED);
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  await sheet.getByText('AmneziaWG parameters').click();
  await expect.element(sheet.getByText(/H3 = 300/)).toBeVisible();
  await sheet.getByRole('button', { name: 'Add tunnel' }).click();
  await vi.waitFor(() => {
    expect(applies()).toHaveLength(1);
  });
  const iface = forSection('network', 'wg_out').find((c) => c.method === 'add');
  expect(iface?.params['values']).toMatchObject({ proto: 'amneziawg', awg_jc: '6', awg_h3: '300', awg_s2: '26' });
  await expect.element(screen.getByText(/AmneziaWG ·/).first()).toBeVisible();
});

test('the same file on firmware without AmneziaWG is never downgraded to plain WireGuard', async () => {
  const screen = await drawPage();
  await screen.getByRole('button', { name: 'Add a tunnel' }).click();
  const sheet = screen.getByRole('dialog', { name: 'Add a tunnel' });
  await sheet.getByRole('textbox', { name: 'The WireGuard config' }).fill(OBFUSCATED);
  await sheet.getByRole('button', { name: 'Read it in' }).click();
  await expect.element(sheet.getByText(/firmware does not include AmneziaWG/)).toBeVisible();
  await expect.element(sheet.getByRole('button', { name: 'Add tunnel' })).toBeDisabled();
  expect(staged()).toEqual([]);
});
