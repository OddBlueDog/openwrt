// The Tailscale page in a real browser, against a pretend router: the first
// sign-in with a page to open and with a key, the blocks switched, saved and
// approved, a kit, a device's ping, and being asked before a save that would
// shut out someone who came in through the tailnet.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { TailscaleStatus } from '@/features/tailscale/model';
import { TailscalePage } from '@/features/tailscale/page';
import type * as Ubus from '@/lib/ubus';
import { laptop, peer, status } from '../tailscale-fixture';
import { renderWithProviders } from './render';

type Options = Record<string, string | string[]>;

interface Pretend {
  /** what's in each config, by section */
  uci: Record<string, Record<string, Record<string, unknown>>>;
  status: unknown;
  login: Record<string, unknown>;
  /** the page that's waiting for someone to sign in on */
  link: string | null;
  calls: { method: string; args: Record<string, unknown> }[];
  applied: number;
}

const router = vi.hoisted((): Pretend => ({ uci: {}, status: undefined, login: {}, link: null, calls: [], applied: 0 }));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  const answer = (object: string, method: string, args: Record<string, unknown>): unknown => {
    if (object === 'milkflint.tailscale') {
      router.calls.push({ method, args });
      switch (method) {
        case 'status':
          return router.status;
        case 'link':
          return { auth_url: router.link };
        case 'login':
          return router.login;
        case 'logout':
          return { ok: true, detail: null };
        case 'ping':
          return { ok: true, ms: 12.4, via: 'relay', through: 'lhr', error: null, detail: null };
        case 'exit_nodes':
          return { nodes: [{ address: '100.64.0.9', name: 'server', online: true, country: null, city: null }] };
        case 'check':
          return { ok: true, udp: false, ipv4: null, ipv6: null, hard_nat: null, relays: [] };
      }
    }
    if (object === 'uci' && method === 'get') {
      const config = router.uci[String(args['config'])];
      return config === undefined ? undefined : { values: config };
    }
    if (object === 'uci' && method === 'changes') return { changes: {} };
    if (object === 'file' && method === 'exec') return { code: 0, stdout: '', stderr: '' };
    return undefined;
  };
  return {
    ...real,
    call: (object: string, method: string, args: Record<string, unknown>, schema?: unknown) => {
      const got = answer(object, method, args);
      if (got === undefined) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.notFound));
      const s = schema as { parse?: (v: unknown) => unknown } | undefined;
      return Promise.resolve(s?.parse === undefined ? got : s.parse(got));
    },
    exec: (object: string, method: string, args: Record<string, unknown> = {}) => {
      if (object !== 'uci') return Promise.resolve();
      const config = (router.uci[String(args['config'])] ??= {});
      const name = String(args['section'] ?? args['name']);
      const values = args['values'] as Options | undefined;
      if (method === 'add')
        config[name] = { '.type': args['type'], '.name': name, '.index': Object.keys(config).length, ...values };
      if (method === 'set') Object.assign(config[name] ?? {}, values);
      if (method === 'delete') {
        if (args['options'] === undefined) Reflect.deleteProperty(config, name);
        else for (const o of args['options'] as string[]) Reflect.deleteProperty(config[name] ?? {}, o);
      }
      if (method === 'apply') router.applied += 1;
      return Promise.resolve();
    },
  };
});

const section = (type: string, name: string, options: Options = {}, index = 0): Record<string, unknown> => ({
  '.type': type,
  '.name': name,
  '.index': index,
  ...options,
});

/** A router with Tailscale in it, never set up; `settings` are what was saved. */
function flint(settings: Options = {}): void {
  router.uci = {
    network: {
      lan: section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
      wan: section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }, 1),
    },
    firewall: {
      zlan: section('zone', 'zlan', { name: 'lan', network: ['lan'], input: 'ACCEPT', forward: 'ACCEPT' }),
      zwan: section('zone', 'zwan', { name: 'wan', network: ['wan'], input: 'REJECT', masq: '1' }, 1),
    },
    dhcp: { dns: section('dnsmasq', 'dns', { domain: 'lan', localservice: '1' }) },
    milkflint: Object.keys(settings).length === 0 ? {} : { tailscale: section('tailscale', 'tailscale', settings) },
    tailscale: { settings: section('settings', 'settings', { port: '41641' }) },
  };
}

const say = (change: Partial<TailscaleStatus> = {}, link: string | null = null): void => {
  router.link = link;
  router.status = status({ sign_in: link !== null, ...change });
};
/** A section as it's in the config now. */
const at = (config: string, name: string): Record<string, unknown> => router.uci[config]?.[name] ?? {};
const saved = (): Record<string, unknown> => at('milkflint', 'tailscale');
const called = (method: string): Record<string, unknown>[] => router.calls.filter((c) => c.method === method).map((c) => c.args);

beforeEach(() => {
  router.calls = [];
  router.applied = 0;
  router.login = { ok: true, auth_url: null, error: null, detail: null };
  flint();
  say();
});

afterEach(async () => {
  await cleanup();
});

function draw(): ReturnType<typeof renderWithProviders> {
  window.location.hash = '#/tailscale';
  return renderWithProviders(
    <TooltipProvider>
      <TailscalePage />
    </TooltipProvider>,
  );
}

/** Set up and saved before, as the page's own save leaves it. */
async function drawSetUp(settings: Options = {}): ReturnType<typeof draw> {
  flint({ enabled: '1', reach: '1', reach_net: ['lan'], ...settings });
  return draw();
}

test('the first time: turned on, then a page to open, and nothing else to decide', async () => {
  say({ state: 'off', me: null, peers: [] });
  const screen = await draw();
  await expect.element(screen.getByRole('heading', { name: 'Put this router in your tailnet' })).toBeVisible();
  await expect.element(screen.getByRole('heading', { name: 'Let my tailnet in' })).not.toBeInTheDocument();
  const url = 'https://login.tailscale.com/a/0123';
  router.login = { ok: true, auth_url: url, error: null, detail: null };
  say({ state: 'needs_login', me: null, peers: [] }, url);
  await screen.getByRole('button', { name: 'Connect' }).click();
  await expect.element(screen.getByRole('link', { name: 'Open the sign-in page' })).toHaveAttribute('href', url);
  await expect.element(screen.getByRole('img', { name: 'QR code of the sign-in page' })).toBeVisible();
  expect(called('login')).toEqual([{}]);
  expect(saved()['enabled']).toBe('1');
  expect(saved()['share']).toBe('0');
  // whoever opens the link has the router: it isn't in what everyone may read
  expect(JSON.stringify(router.status)).not.toContain(url);
  expect(at('firewall', 'tailscale')['input']).toBe('REJECT');

  // signed in on the phone: the page carries on by itself
  say();
  await expect.element(screen.getByRole('heading', { name: 'Connected to sam@example.com' }), { timeout: 5000 }).toBeVisible();
  await expect.element(screen.getByRole('heading', { name: 'Let my tailnet in' })).toBeVisible();

  // signed out in the same visit: how to sign in again, not the link that was used
  say({ state: 'needs_login', me: null, peers: [] });
  await expect.element(screen.getByRole('heading', { name: 'Put this router in your tailnet' }), { timeout: 7000 }).toBeVisible();
  await expect.element(screen.getByRole('link', { name: 'Open the sign-in page' })).not.toBeInTheDocument();
});

test('a crash is said to be one, not a refusal', async () => {
  say({ state: 'off', me: null, peers: [] });
  router.login = { ok: false, auth_url: null, error: 'crashed', detail: 'it crashed (failed to reserve page summary memory)' };
  const screen = await draw();
  await screen.getByRole('radio', { name: 'Use an auth key' }).click();
  await screen.getByLabelText('Auth key', { exact: true }).fill('tskey-auth-secret');
  say({ state: 'needs_login', me: null, peers: [] });
  await screen.getByRole('button', { name: 'Connect' }).click();
  await expect
    .element(screen.getByRole('alert').getByText(/^Tailscale didn’t run: it crashed \(failed to reserve/))
    .toBeVisible();
  await expect.element(screen.getByText(/Tailscale refused/)).not.toBeInTheDocument();
});

test('an auth key is sent once, and left nowhere', async () => {
  say({ state: 'off', me: null, peers: [] });
  router.login = { ok: false, auth_url: null, error: 'refused', detail: 'invalid key' };
  const screen = await draw();
  await screen.getByRole('radio', { name: 'Use an auth key' }).click();
  await expect.element(screen.getByRole('button', { name: 'Connect' })).toBeDisabled();
  await screen.getByLabelText('Auth key', { exact: true }).fill('tskey-auth-secret');
  say({ state: 'needs_login', me: null, peers: [] });
  await screen.getByRole('button', { name: 'Connect' }).click();
  await expect.element(screen.getByRole('alert').getByText('Tailscale refused: invalid key')).toBeVisible();
  expect(called('login')).toEqual([{ auth_key: 'tskey-auth-secret' }]);
  await expect.element(screen.getByLabelText('Auth key', { exact: true })).toHaveValue('');
  expect(JSON.stringify(router.uci)).not.toContain('tskey');
  expect(
    JSON.stringify(
      screen.client
        .getQueryCache()
        .getAll()
        .map((q) => q.state.data),
    ),
  ).not.toContain('tskey');
});

test('a control server of one’s own is checked before anything is saved', async () => {
  say({ state: 'off', me: null, peers: [] });
  const screen = await draw();
  await screen.getByRole('button', { name: 'Name and control server' }).click();
  await screen.getByLabelText('Control server').fill('headscale.example.com');
  await expect.element(screen.getByText('An address like https://headscale.example.com.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Connect' })).toBeDisabled();
  await screen.getByLabelText('Control server').fill('https://headscale.example.com');
  await screen.getByRole('button', { name: 'Connect' }).click();
  await expect.poll(() => saved()['login_server']).toBe('https://headscale.example.com');
});

test('a block is switched on, saved, and says it needs approving', async () => {
  const screen = await drawSetUp();
  await screen.getByRole('switch', { name: 'Share home networks' }).click();
  await expect.element(screen.getByRole('group', { name: 'Networks to share' })).toBeVisible();
  expect(router.applied).toBe(0);
  const me = status().me;
  if (me === null) throw new Error('no me');
  say({ me: { ...me, routes: [{ range: '192.168.1.0/24', approved: false }] } });
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByText('Next, approve the shared networks in your tailnet.')).toBeVisible();
  expect(saved()['share']).toBe('1');
  expect(at('firewall', 'tailscale_to_lan')['dest']).toBe('lan');
  await expect.element(screen.getByText(/^Home network needs your approval\./)).toBeVisible();
  await expect
    .element(screen.getByRole('link', { name: /Approve it in the admin console/ }))
    .toHaveAttribute('href', 'https://login.tailscale.com/admin/machines/100.64.0.1');
});

test('what a save sets up is listed before it, and the sections it’s kept in', async () => {
  const screen = await drawSetUp();
  await expect.element(screen.getByText('What this sets up')).toBeVisible();
  await expect.element(screen.getByText('As saved.')).toBeVisible();
  await expect.element(screen.getByText(/^Opens UDP port 41641 on the internet side/)).toBeVisible();
  await expect.element(screen.getByText('Your tailnet can’t reach your home networks.')).toBeVisible();
  await screen.getByRole('switch', { name: 'Share home networks' }).click();
  await expect.element(screen.getByText('Once saved.')).toBeVisible();
  await expect.element(screen.getByText('Your tailnet reaches every device on Home network.')).toBeVisible();
  await screen.getByRole('button', { name: /The sections it writes/ }).click();
  await expect.element(screen.getByText('tailscale_from_lan, tailscale_to_lan')).toBeVisible();
  expect(router.applied).toBe(0);
});

test('a block with nothing chosen can’t be saved, and says why', async () => {
  const screen = await drawSetUp();
  await screen.getByRole('switch', { name: 'Share home networks' }).click();
  await screen.getByRole('group', { name: 'Networks to share' }).getByRole('button', { name: 'Home network' }).click();
  await expect.element(screen.getByText('Choose what to share, or turn this off.')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Save & apply' })).toBeDisabled();
});

test('another range is checked as it’s added', async () => {
  const screen = await drawSetUp({ share: '1', share_net: ['lan'] });
  await screen.getByRole('button', { name: 'Other addresses' }).click();
  const box = screen.getByRole('textbox', { name: 'Address or range to share' });
  await box.fill('modem');
  await screen.getByRole('button', { name: 'Add' }).click();
  await expect.element(screen.getByText(/“modem” isn’t an address/)).toBeVisible();
  await box.fill('192.168.100.1');
  await screen.getByRole('button', { name: 'Add' }).click();
  await expect.element(screen.getByRole('button', { name: 'Stop sharing 192.168.100.1' })).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.poll(() => saved()['share_range']).toEqual(['192.168.100.1']);
});

test('a kit fills in its blocks and saves nothing by itself', async () => {
  const screen = await drawSetUp();
  await screen.getByRole('button', { name: /Home from anywhere/ }).click();
  for (const name of ['Share home networks', 'DNS for my tailnet', 'Manage the router'])
    await expect.element(screen.getByRole('switch', { name })).toBeChecked();
  await expect.element(screen.getByRole('button', { name: /Home from anywhere/ })).toBeDisabled();
  expect(router.applied).toBe(0);
  await screen.getByRole('button', { name: 'Discard' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Manage the router' })).not.toBeChecked();
});

test('an exit node is chosen from those offered, and the save says what it does', async () => {
  const screen = await drawSetUp({ offer_exit: '1' });
  await screen.getByRole('switch', { name: 'Use an exit node' }).click();
  await expect.element(screen.getByRole('switch', { name: 'Be an exit node' })).not.toBeChecked();
  await expect.element(screen.getByText('Choose an exit node.')).toBeVisible();
  await screen.getByRole('combobox', { name: 'Exit node' }).click();
  await screen.getByRole('option', { name: 'server' }).click();
  await expect.element(screen.getByText(/Home network will use the internet from server/)).toBeVisible();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await expect.poll(() => saved()['exit_node']).toBe('100.64.0.9');
  expect(saved()['exit_name']).toBe('server');
  expect(at('network', 'tailscale_exit_lan')['lookup']).toBe('52');
});

test('a device opens on its details, with a ping', async () => {
  const screen = await drawSetUp();
  const table = screen.getByRole('table', { name: 'Devices in your tailnet' });
  await table.getByRole('button', { name: 'nas' }).click();
  const sheet = screen.getByRole('dialog', { name: 'nas' });
  await expect.element(sheet.getByText('nas.tail1234.ts.net')).toBeVisible();
  await sheet.getByRole('button', { name: 'Ping' }).click();
  await expect.element(sheet.getByRole('status')).toHaveTextContent('12 ms, relayed (lhr).');
  expect(called('ping')).toEqual([{ address: '100.64.0.2' }]);
});

test('many devices can be searched', async () => {
  say({ peers: [...Array.from({ length: 12 }, (_, i) => peer({ id: `n${String(i)}`, name: `pi-${String(i)}` })), laptop()] });
  const screen = await drawSetUp();
  await screen.getByRole('searchbox', { name: 'Find a device' }).fill('windows');
  const table = screen.getByRole('table', { name: 'Devices in your tailnet' });
  await expect.element(table.getByRole('button', { name: 'laptop' })).toBeVisible();
  expect(table.getByRole('button', { name: /^pi-/ }).elements()).toHaveLength(0);
});

test('an expired sign-in is said first, and signing in again makes a new link', async () => {
  const me = status().me;
  if (me === null) throw new Error('no me');
  say({ state: 'needs_login', me: { ...me, expired: true } });
  const screen = await drawSetUp();
  await expect.element(screen.getByText(/sign-in has expired/)).toBeVisible();
  const url = 'https://login.tailscale.com/a/again';
  router.login = { ok: true, auth_url: url, error: null, detail: null };
  say({ state: 'needs_login', me: { ...me, expired: true } }, url);
  await screen.getByRole('button', { name: 'Sign in again' }).click();
  const link = screen.getByRole('link', { name: 'Open the sign-in page' });
  await expect.element(link).toHaveAttribute('href', url);
  expect(called('login')).toEqual([{ renew: true }]);
  // put aside, the blocks are there again, and it can be asked for once more
  await screen.getByRole('button', { name: 'Not now' }).click();
  await expect.element(screen.getByRole('heading', { name: 'Let my tailnet in' })).toBeVisible();
  await screen.getByRole('button', { name: 'Sign in again' }).click();
  await expect.element(link).toBeVisible();
});

test('a sign-in put aside stays aside when asking for another fails', async () => {
  const me = status().me;
  if (me === null) throw new Error('no me');
  const url = 'https://login.tailscale.com/a/again';
  say({ state: 'needs_login', me: { ...me, expired: true } });
  const screen = await drawSetUp();
  await expect.element(screen.getByText(/sign-in has expired/)).toBeVisible();
  router.login = { ok: true, auth_url: url, error: null, detail: null };
  say({ state: 'needs_login', me: { ...me, expired: true } }, url);
  await screen.getByRole('button', { name: 'Sign in again' }).click();
  await screen.getByRole('button', { name: 'Not now' }).click();
  router.login = { ok: false, auth_url: null, error: 'crashed', detail: 'it crashed' };
  await screen.getByRole('button', { name: 'Sign in again' }).click();
  await expect.element(screen.getByText(/it crashed/).first()).toBeVisible();
  // the router still has the old link, which is asked for again: not shown
  await new Promise((done) => setTimeout(done, 300));
  await expect.element(screen.getByRole('link', { name: 'Open the sign-in page' })).not.toBeInTheDocument();
  await expect.element(screen.getByRole('heading', { name: 'Let my tailnet in' })).toBeVisible();
});

test('a key about to run out is replaced while the router stays connected', async () => {
  const me = status().me;
  if (me === null) throw new Error('no me');
  const soon = { ...me, key_expiry: new Date(Date.now() + 3 * 86_400_000).toISOString() };
  const url = 'https://login.tailscale.com/a/early';
  // a link left from another visit takes nobody's page over
  say({ me: soon }, url);
  const screen = await drawSetUp();
  await expect.element(screen.getByText(/sign-in runs out in/)).toBeVisible();
  const link = screen.getByRole('link', { name: 'Open the sign-in page' });
  await expect.element(link).not.toBeInTheDocument();
  router.login = { ok: true, auth_url: url, error: null, detail: null };
  await screen.getByRole('button', { name: 'Sign in again' }).click();
  await expect.element(link).toHaveAttribute('href', url);
  // done: back to the page, with nothing left to say
  say();
  await expect.element(screen.getByRole('heading', { name: 'Let my tailnet in' }), { timeout: 7000 }).toBeVisible();
  await expect.element(screen.getByText(/sign-in runs out in/)).not.toBeInTheDocument();
});

test('sections changed elsewhere are offered back', async () => {
  const screen = await drawSetUp();
  // set up by hand here, so nothing it needs is there yet
  await expect.element(screen.getByText('Something Tailscale needs was changed elsewhere')).toBeVisible();
  await screen.getByRole('button', { name: 'Put them back' }).click();
  await expect.poll(() => at('firewall', 'tailscale')['name']).toBe('tailscale');
  await expect.element(screen.getByText('Something Tailscale needs was changed elsewhere')).not.toBeInTheDocument();
});

test('someone here through the tailnet is asked before a save shuts them out', async () => {
  const me = status().me;
  if (me === null) throw new Error('no me');
  // this page's own host stands for the router's tailnet name
  say({ me: { ...me, dns_name: window.location.hostname, addresses: [] } });
  const screen = await drawSetUp({ admin: '1' });
  await screen.getByRole('switch', { name: 'Manage the router' }).click();
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  const dialog = screen.getByRole('dialog', { name: 'You’re here through Tailscale' });
  await expect.element(dialog).toBeVisible();
  expect(router.applied).toBe(0);
  await dialog.getByRole('button', { name: 'Save anyway' }).click();
  await expect.poll(() => saved()['admin']).toBe('0');
});

test('signing out asks first', async () => {
  const screen = await drawSetUp();
  await screen.getByRole('button', { name: /^More settings/ }).click();
  await screen.getByRole('button', { name: 'Sign out' }).click();
  expect(called('logout')).toEqual([]);
  await screen.getByRole('dialog').getByRole('button', { name: 'Sign out' }).click();
  await expect.poll(() => called('logout')).toHaveLength(1);
});

test('without Tailscale in the image, the page says so', async () => {
  say({ installed: false, state: 'off', me: null, peers: [] });
  const screen = await draw();
  await expect.element(screen.getByText('Tailscale isn’t in this firmware')).toBeVisible();
  await expect.element(screen.getByRole('button', { name: 'Connect' })).not.toBeInTheDocument();
});

test('on without being signed in, it can be turned off again', async () => {
  say({ state: 'needs_login', me: null, peers: [] });
  const screen = await drawSetUp({ share: '1', share_net: ['lan'] });
  await expect.element(screen.getByText('Tailscale is on, but not signed in')).toBeVisible();
  await screen.getByRole('button', { name: 'Turn Tailscale off' }).click();
  await expect.poll(() => saved()['enabled']).toBe('0');
  expect(saved()['share']).toBe('1');
  expect(at('firewall', 'tailscale')).toEqual({});
});

test('a sign-in nobody finished can be ended', async () => {
  say({ state: 'needs_login', me: null, peers: [] }, 'https://login.tailscale.com/a/0123');
  const screen = await drawSetUp();
  await expect.element(screen.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  await screen.getByRole('button', { name: 'Turn Tailscale off' }).click();
  await expect.poll(() => saved()['enabled']).toBe('0');
});

test('a firewall zone made for Tailscale by hand is named, and goes with Connect', async () => {
  say({ state: 'off', by_hand: true, me: null, peers: [] });
  const firewall = router.uci['firewall'] ?? {};
  firewall['cfg0a'] = section('zone', 'cfg0a', { name: 'ts', device: ['tailscale0'], input: 'ACCEPT' }, 2);
  firewall['cfg0b'] = section('forwarding', 'cfg0b', { src: 'ts', dest: 'lan' }, 3);
  const screen = await draw();
  await expect
    .element(
      screen.getByText('Connecting removes the firewall zone “ts”, made for Tailscale before, and what names it: ts to lan.', {
        exact: false,
      }),
    )
    .toBeVisible();
  expect(at('firewall', 'cfg0a')['name']).toBe('ts');
  await screen.getByRole('button', { name: 'Connect' }).click();
  await expect.poll(() => at('firewall', 'tailscale')['input']).toBe('REJECT');
  expect([at('firewall', 'cfg0a'), at('firewall', 'cfg0b')]).toEqual([{}, {}]);
});
