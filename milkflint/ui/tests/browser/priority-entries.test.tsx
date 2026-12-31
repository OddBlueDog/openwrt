// Real page-to-page shortcuts with the household fixture. All calls go to
// the same fake router. A handoff never needs another connection listing.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { type ReactElement, StrictMode } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { type Locator, page } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { ClientsPage } from '@/features/clients/page';
import { LanPage } from '@/features/lan/page';
import { PrioritiesPage } from '@/features/priorities/page';
import { SqmPage } from '@/features/sqm/page';
import { WifiDriverPage } from '@/features/wifi-driver/page';
import { useRoute } from '@/lib/router';
import { refreshRouterMode } from '@/lib/router-mode';
import type * as Ubus from '@/lib/ubus';
import { renderWithProviders } from './render';
import { extraHosts } from './router';

/** `told`: what the router answers instead of the household's, by object.method */
const router = vi.hoisted((): { calls: string[]; ap: boolean; told: Record<string, unknown> } => ({
  calls: [],
  ap: false,
  told: {},
}));
vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  return {
    ...real,
    exec: (object: string, method: string) => {
      router.calls.push(object + '.' + method);
      return Promise.resolve();
    },
    call: async (
      object: string,
      method: string,
      args: Record<string, unknown>,
      schema?: { parse: (raw: unknown) => unknown },
    ) => {
      // Count the request when it starts. Returning to the LAN tab can
      // show cached rows before the refresh's fixture finishes loading.
      const name = object + '.' + method;
      router.calls.push(name);
      const { answer } = await import('./router');
      const extra: Record<string, unknown> = {
        'milkflint.mode.status': { mode: router.ap ? 'ap' : 'router' },
        'network.device.status': { eth1: {} },
        'milkflint.pipeline': {
          cpu: [],
          rings: [],
          tx: { irq: null, thread: null },
          eth_threads: [],
          wifi: { irqs: [], threads: [] },
          rps: [],
          rss: null,
        },
        'milkflint.sqm_status': { qdiscs_ok: true, qdiscs: [] },
      };
      const raw = router.told[name] ?? extra[name] ?? answer('busy', object, method, args);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      return schema ? schema.parse(raw) : raw;
    },
  };
});

function Pages(): ReactElement {
  const route = useRoute();
  if (route === 'lan') return <LanPage />;
  if (route === 'clients') return <ClientsPage />;
  if (route === 'wifi-driver') return <WifiDriverPage />;
  if (route === 'sqm') return <SqmPage />;
  return <PrioritiesPage />;
}
const draw = (path: string) =>
  renderWithProviders(
    <StrictMode>
      <TooltipProvider>
        <Pages />
      </TooltipProvider>
    </StrictMode>,
    { path },
  );
const reads = () => router.calls.filter((c) => c === 'milkflint.connections.list').length;

beforeEach(async () => {
  router.ap = false;
  router.told = {};
  extraHosts.sections = [];
  router.calls = [];
  await refreshRouterMode();
});

afterEach(async () => {
  await cleanup();
  await page.viewport(1400, 1000);
  expect(router.calls.filter((c) => c.startsWith('uci.') && c !== 'uci.get')).toEqual([]);
});

for (const width of [375, 1400])
  test('a LAN row opens its exact rule review with no further read at ' + String(width) + ' px', async () => {
    await page.viewport(width, 900);
    const screen = await draw('/lan/connections');
    const go = screen.getByRole('button', { name: /Create priority rule for studio-mac, TCP to 142\.250\.180\.14:443/ });
    await expect.element(go).toBeVisible();
    expect(screen.getByRole('button', { name: /Create priority rule.*(203\.0\.113\.9|9\.9\.9\.9)/ }).elements()).toHaveLength(0);
    const before = reads();
    await go.click();
    const dialog = screen.getByRole('dialog', { name: 'Create rule' });
    await expect.element(dialog).toBeVisible();
    await expect.element(dialog.getByRole('heading', { name: 'studio-mac · TCP to 142.250.180.14 on port 443' })).toBeVisible();
    expect(window.location.hash).toBe('#/priorities');
    expect(JSON.stringify(history.state)).not.toMatch(/142\.250|studio-mac|192\.168|:01:20/);
    expect(reads()).toBe(before);
    await dialog.getByRole('radio', { name: /Video/ }).click();
    await dialog.getByRole('button', { name: 'Turn on custom rules and add' }).click();
    await expect.element(screen.getByRole('region', { name: 'Unsaved changes' })).toBeVisible();
    await expect.element(screen.getByLabelText('Destination subnet').first()).toHaveValue('142.250.180.14/32');
    expect(reads()).toBe(before);
  });

test('returning through history does not reopen a private connection review', async () => {
  const screen = await draw('/lan/connections');
  const shortcut = screen.getByRole('button', { name: /Create priority rule.*142\.250/ });
  await shortcut.click();
  const dialog = screen.getByRole('dialog', { name: 'Create rule' });
  await dialog.getByRole('button', { name: 'Close' }).click();
  window.history.back();
  await expect.element(shortcut).toBeVisible();
  const before = reads();
  window.history.forward();
  await expect.element(screen.getByRole('button', { name: 'Find traffic' })).toBeVisible();
  await expect.element(dialog).not.toBeInTheDocument();
  expect(reads()).toBe(before);
  expect(JSON.stringify(history.state)).not.toMatch(/142\.250|studio-mac|192\.168|:01:20/);
});

test('edits in the hidden LAN form survive cancelling a shortcut', async () => {
  const screen = await draw('/lan');
  const ip = screen.getByLabelText('Router address', { exact: true });
  await ip.fill('192.168.1.3');
  await screen.getByRole('tab', { name: 'Connections' }).click();
  await screen.getByRole('button', { name: /Create priority rule.*142\.250/ }).click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await screen.getByRole('tab', { name: 'Settings' }).click();
  await expect.element(ip).toHaveValue('192.168.1.3');
});

test('device shortcut preserves the device and waits for an explicit connection read', async () => {
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const shortcut = screen.getByRole('button', { name: 'Prioritise traffic' });
  const name = screen.getByRole('textbox', { name: 'Name', exact: true });
  await name.fill('renamed');
  await shortcut.click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(name).toHaveValue('renamed');
  await shortcut.click();
  await screen.getByRole('button', { name: 'Discard and continue' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByText('studio-mac', { exact: true })).toBeVisible();
  expect(reads()).toBe(0);
  expect(JSON.stringify(history.state)).not.toMatch(/studio-mac|192\.168|:01:20/);
  await dialog.getByRole('button', { name: 'Read connections' }).click();
  await vi.waitFor(() => {
    expect(reads()).toBe(1);
  });
});

/** A repeater that puts its own MAC on the server and the camera behind it. */
const REPEATER = '02:aa:00:00:00:01';
const SERVER = '02:bb:00:00:00:02';
const CAMERA = '02:bb:00:00:00:03';
const connection = {
  l3: 'ipv4',
  l4: 'udp',
  state: null,
  owner: '192.168.1.60',
  remote: '203.0.113.8',
  rport: 3074,
  lport: 45000,
  out_bytes: 900,
  in_bytes: 900,
  offloaded: false,
  inbound: false,
};
function behindRepeater(over: { server?: string; v6?: string[]; leased?: boolean } = {}): void {
  const n = (ip: string, mac: string) => ({ ip, mac, dev: 'br-lan', state: 2, active: true, answered: 5, via_wifi: true });
  const lease = (macaddr: string, ipaddr: string, hostname: string) => ({ macaddr, ipaddr, hostname, expires: 39000 });
  const v6 = over.v6 ?? [];
  router.told = {
    'milkflint.neighbors': {
      neighbors: [n('192.168.1.50', REPEATER), n('192.168.1.60', over.server ?? REPEATER), n('192.168.1.61', REPEATER)],
    },
    'luci-rpc.getDHCPLeases': {
      dhcp_leases: [
        lease(REPEATER, '192.168.1.50', 'hall-repeater'),
        lease(SERVER, '192.168.1.60', 'server'),
        lease(CAMERA, '192.168.1.61', 'camera'),
      ],
      dhcp6_leases:
        v6.length === 0
          ? []
          : [{ macaddr: SERVER, duid: '0003000102bb00000002', ip6addr: v6[0], ip6addrs: v6, hostname: 'server', expires: 39000 }],
    },
    'luci-rpc.getHostHints': { [over.server ?? REPEATER]: { ip6addrs: v6 } },
    'network.interface.dump': {
      interface: [
        {
          interface: 'lan',
          up: true,
          proto: 'static',
          l3_device: 'br-lan',
          'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
          'ipv6-address': [{ address: 'fd00:1::1', mask: 64 }],
        },
        { interface: 'wan', up: true, proto: 'dhcp', 'ipv4-address': [{ address: '203.0.113.47', mask: 24 }] },
      ],
    },
    'milkflint.connections.list': {
      total: 1,
      count: 1,
      max: 31232,
      offloaded: 0,
      partial: false,
      cost_ms: 1,
      family: { ipv4: 1, ipv6: 0 },
      proto: { tcp: 0, udp: 1, other: 0 },
      devices: [{ addr: '192.168.1.60', n: 1, bytes: 1800, in: 900, out: 900 }],
      rows: [connection],
      cut: 0,
    },
  };
}
async function finderFor(name: string): Promise<{ screen: Awaited<ReturnType<typeof draw>>; dialog: Locator }> {
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: `Edit ${name}` }).click();
  await screen.getByRole('button', { name: 'Prioritise traffic' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByText(name, { exact: true })).toBeVisible();
  return { screen, dialog };
}
const source = (screen: Awaited<ReturnType<typeof draw>>) => screen.getByLabelText(/^Source IP, MAC or subnet/).last();

test('behind a repeater: no rule goes by either MAC, and none by an address that wasn’t picked', async () => {
  behindRepeater();
  const { screen, dialog } = await finderFor('server');
  await expect.element(dialog.getByText('Behind hall-repeater')).toBeVisible();
  await expect.element(dialog.getByText(/one for hall-repeater takes everything behind it/)).toBeVisible();
  await expect
    .element(dialog.getByText(/only while the device keeps the address\. To make it last, give the device a fixed/))
    .toBeVisible();
  for (const name of ['Read connections', 'Use preset']) expect(dialog.getByRole('button', { name }).elements()).toHaveLength(0);
  expect(
    dialog
      .getByRole('button', { name: /^Use / })
      .elements()
      .map((b) => b.textContent),
  ).toEqual(['Use 192.168.1.60']);
  await dialog.getByRole('button', { name: 'Add rule manually' }).click();
  await screen.getByRole('button', { name: 'Turn on custom rules' }).click();
  await expect.element(source(screen)).toHaveValue('');
  expect(reads()).toBe(0);
});

test('behind a repeater, by the address picked: its connections, a preset and a manual rule', async () => {
  behindRepeater();
  const { screen, dialog } = await finderFor('server');
  await dialog.getByRole('button', { name: 'Use 192.168.1.60' }).click();
  await expect.element(dialog.getByRole('button', { name: 'Use 192.168.1.60' })).not.toBeInTheDocument();
  await dialog.getByRole('button', { name: 'Read connections' }).click();
  await dialog.getByRole('button', { name: /Create rule.*UDP/ }).click();
  // (named after the step it's at)
  const sheet = screen.getByRole('dialog');
  await expect.element(sheet.getByText(/This rule follows the IP address/)).toBeVisible();
  await expect.element(sheet.getByRole('heading', { name: /^server · UDP to 203\.0\.113\.8/ })).toBeVisible();
  await sheet.getByRole('button', { name: 'Back' }).click();

  await sheet.getByRole('button', { name: 'Use preset', exact: true }).click();
  await sheet.getByLabelText('Search application presets').fill('Minecraft');
  await sheet.getByRole('button', { name: 'Review Minecraft Bedrock' }).click();
  await expect.element(sheet.getByText(/This rule follows the IP address/)).toBeVisible();
  await sheet.getByRole('button', { name: /^Turn on custom rules and add/ }).click();
  await expect.element(source(screen)).toHaveValue('192.168.1.60');
  expect(document.body.textContent).not.toContain(SERVER);
  expect(document.body.textContent).not.toContain(REPEATER);
});

test('behind a repeater with a fixed address: a rule for that address is said to last', async () => {
  behindRepeater();
  extraHosts.sections = [['server_host', { name: 'server', mac: [SERVER], ip: '192.168.1.60' }]];
  const { dialog } = await finderFor('server');
  await expect.element(dialog.getByText(/192\.168\.1\.60 is a fixed address, so a rule for it lasts/)).toBeVisible();
  expect(dialog.getByText(/give the device a fixed address/).elements()).toHaveLength(0);
  await expect.element(dialog.getByRole('button', { name: 'Use 192.168.1.60' })).toBeVisible();
});

test('behind a repeater, a rule written by hand starts from the address picked', async () => {
  behindRepeater();
  const { screen, dialog } = await finderFor('server');
  await dialog.getByRole('button', { name: 'Use 192.168.1.60' }).click();
  await dialog.getByRole('button', { name: 'Add rule manually' }).click();
  await screen.getByRole('button', { name: 'Turn on custom rules' }).click();
  await expect.element(source(screen)).toHaveValue('192.168.1.60');
});

test('behind a repeater with a leased IPv6 address: either address can be picked, and only its own', async () => {
  // no rule sees traffic from the second: it's on none of the router's networks
  behindRepeater({ v6: ['fd00:1::60', '2001:db8:9::60'] });
  const { dialog } = await finderFor('server');
  const offered = () =>
    dialog
      .getByRole('button', { name: /^Use / })
      .elements()
      .map((b) => b.textContent);
  expect(offered()).toEqual(['Use 192.168.1.60', 'Use fd00:1::60']);
  await dialog.getByRole('button', { name: 'Use fd00:1::60' }).click();
  await vi.waitFor(() => {
    expect(offered()).toContain('Use 192.168.1.60');
    expect(offered()).not.toContain('Use fd00:1::60');
  });
});

test('an address another device took since the sheet was opened isn’t offered', async () => {
  behindRepeater();
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: 'Edit server' }).click();
  await expect.element(screen.getByRole('button', { name: 'Prioritise traffic' })).toBeVisible();
  behindRepeater({ server: '02:cc:00:00:00:09' });
  await screen.getByRole('button', { name: 'Prioritise traffic' }).click();
  const dialog = screen.getByRole('dialog', { name: 'Find traffic' });
  await expect.element(dialog.getByText(/No confirmed addresses for this device/)).toBeVisible();
  expect(dialog.getByRole('button', { name: /^Use / }).elements()).toHaveLength(0);
});

test('joined to this router directly, the same device is taken by its MAC again; so is the repeater itself', async () => {
  behindRepeater({ server: SERVER });
  for (const [name, mac] of [
    ['server', SERVER],
    ['hall-repeater', REPEATER],
  ] as const) {
    const { screen, dialog } = await finderFor(name);
    expect(dialog.getByText(/^Behind /).elements()).toHaveLength(0);
    await expect.element(dialog.getByRole('button', { name: 'Read connections' })).toBeVisible();
    await dialog.getByRole('button', { name: 'Add rule manually' }).click();
    await screen.getByRole('button', { name: 'Turn on custom rules' }).click();
    await expect.element(source(screen)).toHaveValue(mac);
    await cleanup();
  }
});

test('a connection from behind a repeater: a rule for that address, not for everything behind it', async () => {
  behindRepeater();
  const screen = await draw('/lan/connections');
  await screen.getByRole('button', { name: /Create priority rule.*203\.0\.113\.8/ }).click();
  const dialog = screen.getByRole('dialog', { name: 'Create rule' });
  await expect.element(dialog.getByRole('heading', { name: /^server · UDP to 203\.0\.113\.8/ })).toBeVisible();
  await expect.element(dialog.getByText(/This rule follows the IP address/)).toBeVisible();
  await dialog.getByRole('radio', { name: /Gaming/ }).click();
  await dialog.getByRole('button', { name: 'Turn on custom rules and add' }).click();
  await expect.element(source(screen)).toHaveValue('192.168.1.60');
});

test('a device’s links start where their heading does, one as tall as the other', async () => {
  const screen = await draw('/clients');
  await screen.getByRole('button', { name: 'Edit studio-mac' }).click();
  const more = screen.getByRole('region', { name: 'More for this device' });
  await expect.element(more).toBeVisible();
  const words = (el: Element | undefined): DOMRect => {
    const range = document.createRange();
    if (el !== undefined) range.selectNodeContents(el);
    return range.getBoundingClientRect();
  };
  const links = [...more.element().querySelectorAll('button, a')];
  expect(links.map((el) => el.textContent)).toEqual(['Prioritise traffic', expect.stringMatching(/./)]);
  const heading = words(more.element().querySelector('h3') ?? undefined);
  for (const link of links) expect(words(link).left).toBeCloseTo(heading.left, 0);
  expect(links[0]?.getBoundingClientRect().height).toBeCloseTo(links[1]?.getBoundingClientRect().height ?? 0, 0);
});

test('Wi-Fi driver opens the comparison at the selected AP and links back to the corresponding field', async () => {
  const screen = await draw('/wifi-driver');
  await screen.getByRole('button', { name: 'Compare traffic priorities' }).last().click();
  const delivery = screen.getByRole('combobox', { name: 'Delivery to device' });
  await expect.element(delivery).toHaveTextContent('Brightwater_5ghz · 5 GHz · default_radio1');
  await screen.getByRole('button', { name: 'View networks' }).click();
  await screen.getByRole('button', { name: 'Wi-Fi driver' }).last().click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('radio1-qosMap');
  });
  expect(reads()).toBe(0);
});

test('an unsaved priorities draft guards the Wi-Fi driver link and keeps the target after confirmation', async () => {
  const screen = await draw('/priorities');
  await screen.getByRole('switch', { name: 'Automatic traffic priorities' }).click();
  await screen.getByRole('button', { name: 'View networks' }).click();
  const go = screen.getByRole('button', { name: 'Wi-Fi driver' }).last();
  await go.click();
  await screen.getByRole('button', { name: 'Cancel' }).click();
  await expect.element(go).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
  await go.click();
  await screen.getByRole('button', { name: 'Discard and continue' }).click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('radio1-qosMap');
  });
  expect(reads()).toBe(0);
});

test('Wi-Fi priority settings stay available without the priorities shortcut in access point mode', async () => {
  router.ap = true;
  await refreshRouterMode();
  const screen = await draw('/wifi-driver');
  await expect.element(screen.getByRole('heading', { name: 'Group traffic and priorities' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Compare traffic priorities' }).elements()).toHaveLength(0);
  expect(reads()).toBe(0);
});

test('old links to the tab in Smart Queue open the page, with nothing to go back through', async () => {
  const before = history.length;
  const screen = await draw('/sqm/priorities');
  await expect.element(screen.getByRole('heading', { name: 'Traffic priorities (DSCP)' })).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
  // the address set by the test is one entry; the redirect adds none
  expect(history.length).toBeLessThanOrEqual(before + 1);
});

test('the two pages lead to each other, and to the part that’s meant', async () => {
  const screen = await draw('/priorities');
  await screen.getByRole('button', { name: 'Queue settings' }).click();
  await vi.waitFor(() => {
    expect(document.activeElement?.id).toBe('mode');
  });
  await screen.getByRole('link', { name: 'Traffic priorities', exact: true }).last().click();
  await expect.element(screen.getByRole('heading', { name: 'Traffic priorities (DSCP)' })).toBeVisible();
  expect(window.location.hash).toBe('#/priorities');
});
